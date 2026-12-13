//! Side panel: slim icon rail (Sessions, Files) and the panel next to it
//! (saved-session tree or the SFTP browser of the active session).

use super::*;
use super::menu::{compact_menu, menu_item};
use super::toolbar::{ghost_button, ghost_fill, hover_active, paint_chevron, paint_icon, section_title, Glyph};
use crate::icons::Icon;
use crate::motion;
use egui::pos2;

const RAIL_W: f32 = 40.0;
const RAIL_BUTTON: f32 = 28.0;
const RAIL_GAP: f32 = 4.0;
const HEADER_H: f32 = 32.0;
/// Horizontal inset of tree rows (their hover/selection pill).
const ROW_INSET: f32 = 5.0;
const INDENT: f32 = 14.0;

/// What is selected in the session tree (kept in egui's memory, like a widget state).
/// Several sessions can be selected at once; a folder is selected on its own.
#[derive(Clone, Debug, Default, PartialEq)]
struct TreeSelection {
    sessions: Vec<Uuid>,
    folder: Option<String>,
    /// Where a Shift+click range starts: the last session clicked without Shift.
    anchor: Option<Uuid>,
}

impl TreeSelection {
    fn folder(folder: &str) -> Self {
        TreeSelection { folder: Some(folder.to_owned()), ..TreeSelection::default() }
    }

    fn session(id: Uuid) -> Self {
        TreeSelection { sessions: vec![id], anchor: Some(id), folder: None }
    }

    /// A click on session `id`, with the sessions in the order the tree shows them.
    /// A plain click selects it alone, Ctrl+click (Cmd on macOS) adds or removes it,
    /// Shift+click selects the range from the anchor, and Ctrl+Shift+click adds that range.
    fn click(&mut self, id: Uuid, modifiers: Modifiers, order: &[Uuid]) {
        let range = modifiers.shift.then(|| {
            let from = order.iter().position(|s| Some(*s) == self.anchor)?;
            let to = order.iter().position(|s| *s == id)?;
            Some(&order[from.min(to)..=from.max(to)])
        });
        self.folder = None;
        match range.flatten() {
            Some(range) => {
                if !modifiers.command {
                    self.sessions.clear();
                }
                for s in range {
                    if !self.sessions.contains(s) {
                        self.sessions.push(*s);
                    }
                }
            }
            None if modifiers.command => {
                match self.sessions.iter().position(|s| *s == id) {
                    Some(i) => {
                        self.sessions.remove(i);
                    }
                    None => self.sessions.push(id),
                }
                self.anchor = Some(id);
            }
            None => *self = TreeSelection::session(id),
        }
    }
}

/// One frame of the session tree: the selection being edited, the sessions in the order
/// they are shown, and a click to apply once the whole tree is laid out (a Shift+click
/// range can reach rows below the clicked one).
struct TreeFrame {
    selection: TreeSelection,
    order: Vec<Uuid>,
    click: Option<(Uuid, Modifiers)>,
}

fn selection_id() -> Id {
    Id::unique("sidebar-tree-selection")
}

fn folder_open_id(folder: &str) -> Id {
    Id::unique(("sidebar-folder-open", folder))
}

fn parent_of(folder: &str) -> &str {
    folder.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
}

fn truncate(painter: &egui::Painter, text: &str, size: f32, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(8.0));
    painter.layout_job(job)
}

/// Up/Down moves the highlighted entry of a suggestion list attached to `field`.
pub(super) fn suggestion_pick(ui: &Ui, field: &egui::Response, pick_id: Id, len: usize) -> Option<usize> {
    let mut pick: Option<usize> = ui.data(|d| d.get_temp(pick_id)).flatten();
    if field.changed() || len == 0 {
        pick = None;
    }
    if field.has_focus() && len > 0 {
        let (down, up) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
            )
        });
        if down {
            pick = Some(pick.map_or(0, |p| (p + 1).min(len - 1)));
        }
        if up {
            pick = pick.and_then(|p| p.checked_sub(1));
        }
    }
    ui.data_mut(|d| d.insert_temp(pick_id, pick));
    pick
}

impl SidebarTab {
    fn available(self, files_in_main: bool) -> bool {
        self == Self::Sessions || !files_in_main
    }
}

impl RustXtermApp {
    pub(super) fn sidebar_available(&self, tab: SidebarTab) -> bool {
        tab.available(self.active_term().is_some_and(|t| t.sftp_only))
    }

    /// Suppress a duplicate Files panel without changing the saved visibility
    /// or the panel to restore when returning to a terminal.
    pub(super) fn sidebar_open(&self) -> bool {
        self.settings.show_sidebar && self.sidebar_available(self.sidebar)
    }

    pub(super) fn toggle_sidebar(&mut self) {
        if self.sidebar_open() {
            self.settings.show_sidebar = false;
            self.mark_settings_dirty();
        } else {
            let tab = if self.sidebar_available(self.sidebar) { self.sidebar } else { SidebarTab::Sessions };
            self.show_sidebar_tab(tab);
        }
    }

    /// The rail stays visible when the panel is closed.
    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        let open = self.sidebar_open();
        let frame = Frame::new().fill(theme::BG_SURFACE());
        let panel = if open {
            egui::Panel::left("sidebar")
                .resizable(true)
                .default_size(self.settings.sidebar_width)
                .size_range(240.0..=720.0)
        } else {
            egui::Panel::left("sidebar-rail").resizable(false).exact_size(RAIL_W)
        };
        let resp = panel.show_separator_line(false).frame(frame).show(ui, |ui| {
            let full = ui.available_rect_before_wrap();
            ui.allocate_rect(full, Sense::hover());
            let painter = ui.painter().clone();
            let hairline = Stroke::new(1.0, theme::BORDER());
            painter.vline(full.right() - 0.5, full.y_range(), hairline);
            let rail = Rect::from_min_max(full.min, pos2(full.left() + RAIL_W, full.bottom()));
            self.sidebar_rail(ui, rail);
            if !open {
                return;
            }
            painter.vline(rail.right() + 0.5, full.y_range(), hairline);
            let panel = Rect::from_min_max(pos2(rail.right() + 1.0, full.top()), pos2(full.right() - 1.0, full.bottom()));
            // The panel's content fades in when it opens or switches; its width never
            // animates (that would resize the terminal on every frame).
            let shown = match self.sidebar {
                SidebarTab::Sessions => "sessions",
                SidebarTab::Sftp => "files",
            };
            let t = motion::appear(ui.ctx(), Id::unique(("sidebar-panel", shown)), motion::NORMAL);
            ui.multiply_opacity(motion::fade_in(t));
            match self.sidebar {
                SidebarTab::Sessions => self.sessions_panel(ui, panel),
                SidebarTab::Sftp => self.files_panel(ui, panel),
            }
        });
        if open {
            let width = resp.response.rect.width();
            if (width - self.settings.sidebar_width).abs() > 1.0 {
                self.settings.sidebar_width = width;
                self.mark_settings_dirty();
            }
        }
    }

    fn sidebar_rail(&mut self, ui: &mut Ui, rail: Rect) {
        let items = [
            (SidebarTab::Sessions, Icon::SidebarSessions, "Sessions"),
            (SidebarTab::Sftp, Icon::SidebarSftp, "Files (SFTP)"),
        ];
        let slot = |k: usize| {
            Rect::from_center_size(
                pos2(rail.center().x, rail.top() + 6.0 + RAIL_BUTTON / 2.0 + k as f32 * (RAIL_BUTTON + RAIL_GAP)),
                egui::Vec2::splat(RAIL_BUTTON),
            )
        };
        // The active indicator (pill + accent bar) slides between items and fades
        // out while the panel is hidden.
        let ctx = ui.ctx().clone();
        let current = items.iter().position(|(tab, ..)| *tab == self.sidebar).unwrap_or(0);
        let y = motion::follow(&ctx, Id::unique("rail-indicator-y"), slot(current).center().y, motion::NORMAL);
        let on = motion::toggle(&ctx, Id::unique("rail-indicator-on"), self.sidebar_open(), motion::NORMAL);
        if on > 0.0 && self.sidebar_available(self.sidebar) {
            let pill = Rect::from_center_size(pos2(rail.center().x, y), egui::Vec2::splat(RAIL_BUTTON));
            let painter = ui.painter();
            painter.rect_filled(pill, theme::RADIUS_CONTROL, theme::BG_ACTIVE().gamma_multiply(on));
            let bar = Rect::from_min_max(pos2(rail.left(), pill.top() + 7.0), pos2(rail.left() + 2.0, pill.bottom() - 7.0));
            painter.rect_filled(bar, 1.0, theme::ACCENT().gamma_multiply(on));
        }
        for (k, (tab, icon, tip)) in items.into_iter().enumerate() {
            if !self.sidebar_available(tab) {
                continue;
            }
            let rect = slot(k);
            let active = self.settings.show_sidebar && self.sidebar == tab;
            let id = Id::unique(("sidebar-rail", k));
            let resp = ui.interact(rect, id, Sense::click());
            let (hover, act) = hover_active(ui, id, resp.hovered(), active);
            let painter = ui.painter();
            let fill = ghost_fill(hover * (1.0 - act), 0.0);
            if fill.a() > 0 {
                painter.rect_filled(rect, theme::RADIUS_CONTROL, fill);
            }
            let color = motion::mix(motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover), theme::ACCENT(), act);
            let size = theme::ICON_TOOLBAR;
            paint_icon(painter, icon, Rect::from_center_size(rect.center(), vec2(size, size)), color);
            if resp.on_hover_text(tip).clicked() {
                if active {
                    self.toggle_sidebar();
                } else {
                    self.show_sidebar_tab(tab);
                }
            }
        }
    }

    /// Panel header with the section title; returns its rect (callers add actions).
    fn panel_header(ui: &mut Ui, panel: Rect, title: &str) -> Rect {
        let header = Rect::from_min_size(panel.min, vec2(panel.width(), HEADER_H));
        ui.scope_builder(
            UiBuilder::new()
                .id_salt(("panel-header", title))
                .max_rect(header.shrink2(vec2(12.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.label(section_title(title));
            },
        );
        header
    }

    fn files_panel(&mut self, ui: &mut Ui, panel: Rect) {
        let header = Self::panel_header(ui, panel, "Files");
        let body = Rect::from_min_max(pos2(panel.left() + 6.0, header.bottom()), pos2(panel.right() - 6.0, panel.bottom() - 4.0));
        ui.scope_builder(
            UiBuilder::new().id_salt("files-panel").max_rect(body).layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.shrink_clip_rect(body);
                let show_hidden = self.settings.sftp_show_hidden;
                let active = self.active;
                match self.tabs.get_mut(active).and_then(Tab::term_mut) {
                    Some(t) => {
                        t.sftp.remote_monitoring_active = *t.status.lock().monitoring.borrow();
                        t.sftp.ui(ui, show_hidden, true);
                        if t.sftp.remote_monitoring_toggled {
                            let s = t.status.lock();
                            let on = !*s.monitoring.borrow();
                            s.monitoring.send_replace(on);
                        }
                    }
                    None => SftpBrowser::default().ui(ui, show_hidden, true),
                }
            },
        );
    }

    fn sessions_panel(&mut self, ui: &mut Ui, panel: Rect) {
        let header = Self::panel_header(ui, panel, "Sessions");
        // Header actions: new session, new folder.
        let b1 = Rect::from_center_size(pos2(header.right() - 18.0, header.center().y), vec2(22.0, 22.0));
        let b2 = b1.translate(vec2(-24.0, 0.0));
        if ghost_button(ui, b1, Id::unique("sessions-new"), Glyph::Plus, false)
            .on_hover_text("New session")
            .clicked()
        {
            self.pending.push(Action::NewSession { folder: String::new() });
        }
        if ghost_button(ui, b2, Id::unique("sessions-new-folder"), Glyph::Icon(Icon::NewFolder), false)
            .on_hover_text("New folder")
            .clicked()
        {
            self.modal = Some(Modal::NewFolder {
                parent: String::new(),
                name: String::new(),
            });
        }
        let header_menu = ui.interact(
            Rect::from_min_max(header.min, pos2(b2.left() - 2.0, header.bottom())),
            Id::unique("sessions-header"),
            Sense::click(),
        );
        header_menu.context_menu(|ui| self.folder_menu(ui, ""));

        let body = Rect::from_min_max(pos2(panel.left(), header.bottom()), panel.max);
        let filter = self.quick_connect.trim().to_lowercase();
        let mut selection: TreeSelection = ui.data(|d| d.get_temp(selection_id())).unwrap_or_default();
        selection.sessions.retain(|id| self.store.get(*id).is_some());
        let mut tree = TreeFrame { selection, order: Vec::new(), click: None };
        ui.scope_builder(
            UiBuilder::new().id_salt("sessions-tree").max_rect(body).layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.shrink_clip_rect(body);
                egui::ScrollArea::vertical()
                    .id_salt("sessions-tree-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if filter.is_empty() {
                            self.folder_contents(ui, "", 0, None, &mut tree);
                        } else {
                            let matches = self.matching_sessions(&filter);
                            if matches.is_empty() {
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(14.0);
                                    ui.label(
                                        RichText::new("No saved session matches.\nPress Enter to connect.").color(theme::TEXT_MUTED()),
                                    );
                                });
                            }
                            self.folder_contents(ui, "", 0, Some(&matches), &mut tree);
                        }
                        if self.store.sessions.is_empty() && filter.is_empty() {
                            self.sessions_empty_state(ui);
                        }
                        // Clicks on the empty area below the tree.
                        let rest = ui.available_rect_before_wrap();
                        if rest.height() > 0.0 {
                            let resp = ui.allocate_rect(rest, Sense::click());
                            if resp.clicked() {
                                tree.selection = TreeSelection::default();
                            }
                            resp.context_menu(|ui| self.folder_menu(ui, ""));
                        }
                    });
            },
        );
        if let Some((id, modifiers)) = tree.click {
            tree.selection.click(id, modifiers, &tree.order);
        }
        ui.data_mut(|d| d.insert_temp(selection_id(), tree.selection));
    }

    fn sessions_empty_state(&mut self, ui: &mut Ui) {
        use crate::dialogs::widgets;
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                crate::icons::show_tinted(ui, Icon::SidebarSessions, 20.0, theme::TEXT_MUTED());
                ui.label(RichText::new("No saved sessions yet").color(theme::TEXT_DIM()));
                ui.label(
                    RichText::new("Create one, or import from MobaXterm.")
                        .small()
                        .color(theme::TEXT_MUTED()),
                );
                ui.add_space(2.0);
                if widgets::primary_button(ui, "New session").clicked() {
                    self.pending.push(Action::NewSession { folder: String::new() });
                }
                if widgets::secondary_button(ui, "Import from MobaXterm").clicked() {
                    self.pending.push(Action::ImportMoba(None));
                }
            });
        });
    }

    /// Saved sessions whose name, target or folder contains `text` (case-insensitive).
    pub(super) fn matching_sessions(&self, text: &str) -> Vec<Uuid> {
        let needle = text.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<&Session> = self
            .store
            .sessions
            .iter()
            .filter(|s| {
                s.display_name().to_lowercase().contains(&needle)
                    || s.target_label().to_lowercase().contains(&needle)
                    || s.folder.to_lowercase().contains(&needle)
            })
            .collect();
        found.sort_by_key(|s| s.display_name().to_lowercase());
        found.into_iter().map(|s| s.id).collect()
    }

    /// Suggestion popover under a search field. Returns the session that was clicked.
    pub(super) fn session_suggestions(&self, ui: &Ui, anchor: Rect, matches: &[Uuid], pick: Option<usize>, text: &str) -> Option<Uuid> {
        let mut clicked = None;
        egui::Area::new(Id::unique(("session-suggestions", anchor.left() as i32)))
            .order(egui::Order::Foreground)
            .fixed_pos(anchor.left_bottom() + vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                Frame::popup(ui.style()).inner_margin(Margin::same(4)).show(ui, |ui| {
                    ui.set_width(anchor.width() - 8.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if matches.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(6.0);
                            ui.label(RichText::new(format!("Press Enter to connect to \"{text}\"")).color(theme::TEXT_DIM()));
                        });
                        ui.add_space(4.0);
                    }
                    for (k, id) in matches.iter().enumerate() {
                        let Some(s) = self.store.get(*id) else { continue };
                        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                        let row_id = Id::unique(("session-suggestion", *id));
                        let resp = ui.interact(row, row_id, Sense::click());
                        let (hover, _) = hover_active(ui, row_id, resp.hovered() || pick == Some(k), false);
                        let painter = ui.painter();
                        let fill = ghost_fill(hover, 0.0);
                        if fill.a() > 0 {
                            painter.rect_filled(row, theme::RADIUS_CONTROL, fill);
                        }
                        let ty = s.session_type();
                        paint_icon(
                            painter,
                            crate::icons::for_session(ty),
                            Rect::from_center_size(pos2(row.left() + 14.0, row.center().y), vec2(theme::ICON_SMALL, theme::ICON_SMALL)),
                            theme::session_tint(ty),
                        );
                        let name = truncate(painter, &s.display_name(), theme::FONT_BODY, theme::TEXT(), row.width() * 0.55);
                        let name_w = name.size().x;
                        painter.galley(pos2(row.left() + 30.0, row.center().y - name.size().y / 2.0), name, theme::TEXT());
                        let target = truncate(painter, &s.target_label(), theme::FONT_SMALL, theme::TEXT_MUTED(), row.width() - name_w - 56.0);
                        painter.galley(
                            pos2(row.right() - 10.0 - target.size().x, row.center().y - target.size().y / 2.0),
                            target,
                            theme::TEXT_MUTED(),
                        );
                        if resp.clicked() {
                            clicked = Some(*id);
                        }
                    }
                });
            });
        clicked
    }

    /// One 24px tree row with a stable `id`. `expand` is `Some(open)` for folders
    /// (the chevron turns as it opens); `detail` is shown right-aligned in muted
    /// text (always for folders, fading in on hover for sessions).
    #[allow(clippy::too_many_arguments)]
    fn tree_row(
        &mut self,
        ui: &mut Ui,
        id: Id,
        depth: usize,
        icon: Icon,
        tint: Color32,
        label: &str,
        detail: &str,
        expand: Option<bool>,
        selected: bool,
    ) -> egui::Response {
        let (full, _) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_H), Sense::hover());
        let resp = ui.interact(full, id, Sense::click());
        let (hover, sel) = hover_active(ui, id, resp.hovered(), selected);
        let turn = expand.map(|open| motion::follow(ui.ctx(), id.with("turn"), if open { 1.0 } else { 0.0 }, motion::NORMAL));
        if !ui.is_rect_visible(full) {
            return resp;
        }
        let rect = full.shrink2(vec2(ROW_INSET, 1.0));
        let painter = ui.painter();
        let fill = ghost_fill(hover * (1.0 - sel), sel);
        if fill.a() > 0 {
            painter.rect_filled(rect, theme::RADIUS_CONTROL, fill);
        }
        let x0 = rect.left() + 5.0 + depth as f32 * INDENT;
        let cy = rect.center().y;
        if let Some(turn) = turn {
            paint_chevron(painter, pos2(x0 + 5.0, cy), 11.0, turn, theme::TEXT_MUTED());
        }
        let icon_rect = Rect::from_min_size(pos2(x0 + 14.0, cy - theme::ICON_SMALL / 2.0), vec2(theme::ICON_SMALL, theme::ICON_SMALL));
        paint_icon(painter, icon, icon_rect, tint);
        let text_left = icon_rect.right() + 7.0;
        // The detail (a session's target) fades in on hover; its width follows the
        // fade so the name's truncation never jumps.
        let reveal = if expand.is_some() { 1.0 } else { hover };
        let detail_galley = (!detail.is_empty() && reveal > 0.01)
            .then(|| truncate(painter, detail, theme::FONT_SMALL, theme::TEXT_MUTED(), rect.width() * 0.45 * reveal));
        let detail_w = detail_galley.as_ref().map_or(0.0, |g| g.size().x + 10.0 * reveal);
        let color = motion::mix(motion::mix(theme::TEXT_DIM(), theme::TEXT(), 0.75), theme::TEXT(), hover.max(sel));
        let name = truncate(painter, label, theme::FONT_BODY, color, rect.right() - 8.0 - detail_w - text_left);
        painter.galley(pos2(text_left, cy - name.size().y / 2.0), name, color);
        if let Some(g) = detail_galley {
            let muted = theme::TEXT_MUTED().gamma_multiply(reveal);
            painter.galley(pos2(rect.right() - 7.0 - g.size().x, cy - g.size().y / 2.0), g, muted);
        }
        resp
    }

    pub(super) fn folder_menu(&mut self, ui: &mut Ui, folder: &str) {
        compact_menu(ui);
        if menu_item(ui, Some(Icon::Session), "New session", "", true).clicked() {
            self.pending.push(Action::NewSession { folder: folder.to_owned() });
            ui.close();
        }
        if menu_item(ui, Some(Icon::NewFolder), "New folder", "", true).clicked() {
            self.modal = Some(Modal::NewFolder {
                parent: folder.to_owned(),
                name: String::new(),
            });
            ui.close();
        }
        if folder.is_empty() {
            ui.separator();
            if menu_item(ui, None, "Import from MobaXterm…", "", true).clicked() {
                self.pending.push(Action::ImportMoba(None));
                ui.close();
            }
            return;
        }
        if menu_item(ui, Some(Icon::Rename), "Rename folder", "", true).clicked() {
            let name = folder.rsplit('/').next().unwrap_or(folder).to_owned();
            self.modal = Some(Modal::RenameFolder {
                folder: folder.to_owned(),
                name,
            });
            ui.close();
        }
        if menu_item(ui, Some(Icon::Delete), "Delete folder", "", true).clicked() {
            self.modal = Some(Modal::ConfirmDeleteFolder(folder.to_owned()));
            ui.close();
        }
        ui.separator();
        if menu_item(ui, None, "Open all sessions in folder", "", true).clicked() {
            let ids: Vec<Uuid> = self
                .store
                .sessions
                .iter()
                .filter(|s| s.folder == folder)
                .map(|s| s.id)
                .collect();
            for id in ids {
                self.pending.push(Action::OpenSaved(id));
            }
            ui.close();
        }
    }

    /// Sub-folders then sessions of `folder`. With `only`, just the listed sessions
    /// (and the folders leading to them, expanded) are shown.
    fn folder_contents(&mut self, ui: &mut Ui, folder: &str, depth: usize, only: Option<&[Uuid]>, tree: &mut TreeFrame) {
        let mut children: Vec<String> = self
            .store
            .folders
            .iter()
            .filter(|f| parent_of(f) == folder && !f.is_empty())
            .cloned()
            .collect();
        children.sort_by_key(|f| f.to_lowercase());
        for child in children {
            let prefix = format!("{child}/");
            let inside = |s: &&Session| s.folder == child || s.folder.starts_with(&prefix);
            let count = self.store.sessions.iter().filter(inside).count();
            if let Some(ids) = only && !self.store.sessions.iter().filter(inside).any(|s| ids.contains(&s.id)) {
                continue;
            }
            let name = child.rsplit('/').next().unwrap_or(&child).to_owned();
            let open_id = folder_open_id(&child);
            let open = only.is_some() || ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
            let icon = if open { Icon::FolderOpen } else { Icon::Folder };
            let selected = tree.selection.folder.as_ref() == Some(&child);
            let row_id = Id::unique(("tree-folder", child.as_str()));
            let resp = self.tree_row(ui, row_id, depth, icon, theme::TEXT_DIM(), &name, &count.to_string(), Some(open), selected);
            // Folders toggle on click (like modern file trees) and on double-click. With
            // Ctrl/Cmd or Shift held they only open or close, keeping a multi-selection.
            if resp.clicked() {
                ui.data_mut(|d| d.insert_temp(open_id, !open));
                let modifiers = ui.input(|i| i.modifiers);
                if !(modifiers.command || modifiers.shift) {
                    tree.selection = TreeSelection::folder(&child);
                }
            }
            if resp.secondary_clicked() {
                tree.selection = TreeSelection::folder(&child);
            }
            resp.context_menu(|ui| self.folder_menu(ui, &child));
            if open {
                // Freshly expanded children fade in.
                let t = motion::appear(ui.ctx(), row_id.with("children"), motion::NORMAL);
                ui.scope(|ui| {
                    ui.multiply_opacity(motion::fade_in(t));
                    self.folder_contents(ui, &child, depth + 1, only, tree);
                });
            }
        }
        let mut sessions: Vec<(Uuid, String, SessionType, String, String)> = self
            .store
            .sessions
            .iter()
            .filter(|s| s.folder == folder && only.is_none_or(|ids| ids.contains(&s.id)))
            .map(|s| (s.id, s.display_name(), s.session_type(), s.target_label(), s.comment.clone()))
            .collect();
        sessions.sort_by_key(|s| s.1.to_lowercase());
        for (id, name, ty, target, comment) in sessions {
            tree.order.push(id);
            let selected = tree.selection.sessions.contains(&id);
            let row_id = Id::unique(("tree-session", id));
            let icon = crate::icons::for_session(ty);
            let resp = self.tree_row(ui, row_id, depth, icon, theme::session_tint(ty), &name, &target, None, selected);
            let resp = if comment.is_empty() {
                resp
            } else {
                resp.on_hover_text(comment.as_str())
            };
            if resp.clicked() {
                tree.click = Some((id, ui.input(|i| i.modifiers)));
            }
            // Right-clicking inside a multi-selection keeps it; elsewhere it selects that row.
            if resp.secondary_clicked() && !selected {
                tree.selection = TreeSelection::session(id);
            }
            if resp.double_clicked() {
                self.pending.push(Action::OpenSaved(id));
            }
            let selection = &tree.selection.sessions;
            if selection.len() > 1 && selection.contains(&id) {
                let ids = selection.clone();
                resp.context_menu(|ui| self.selection_menu(ui, &ids));
            } else {
                resp.context_menu(|ui| self.session_menu(ui, id, &target));
            }
        }
    }

    /// "Move to folder" submenu: the top level and every folder.
    fn move_menu(&mut self, ui: &mut Ui, ids: &[Uuid]) {
        let mut folders: Vec<String> = self.store.folders.iter().filter(|f| !f.is_empty()).cloned().collect();
        folders.sort_by_key(|f| f.to_lowercase());
        super::menu::submenu(ui, Some(Icon::Folder), "Move to folder", |ui| {
            let targets = std::iter::once(("Top level", "")).chain(folders.iter().map(|f| (f.as_str(), f.as_str())));
            for (label, folder) in targets {
                let here = ids.iter().all(|id| self.store.get(*id).is_some_and(|s| s.folder == folder));
                if menu_item(ui, None, label, "", !here).clicked() {
                    self.pending.push(Action::MoveSessions { ids: ids.to_vec(), folder: folder.to_owned() });
                    ui.close();
                }
            }
        });
    }

    /// Context menu of a multi-selection in the session tree.
    fn selection_menu(&mut self, ui: &mut Ui, ids: &[Uuid]) {
        compact_menu(ui);
        let n = ids.len();
        if menu_item(ui, Some(Icon::StartTerminal), &format!("Connect {n} sessions"), "", true).clicked() {
            for id in ids {
                self.pending.push(Action::OpenSaved(*id));
            }
            ui.close();
        }
        self.move_menu(ui, ids);
        ui.separator();
        if menu_item(ui, Some(Icon::Delete), &format!("Delete {n} sessions"), "", true).clicked() {
            self.modal = Some(Modal::ConfirmDeleteSessions(ids.to_vec()));
            ui.close();
        }
    }

    fn session_menu(&mut self, ui: &mut Ui, id: Uuid, target: &str) {
        compact_menu(ui);
        if menu_item(ui, Some(Icon::StartTerminal), "Connect", "Double-click", true).clicked() {
            self.pending.push(Action::OpenSaved(id));
            ui.close();
        }
        if menu_item(ui, Some(Icon::Rename), "Edit session…", "", true).clicked() {
            self.pending.push(Action::EditSession(id));
            ui.close();
        }
        if menu_item(ui, None, "Duplicate", "", true).clicked() {
            self.pending.push(Action::DuplicateSession(id));
            ui.close();
        }
        if menu_item(ui, None, "Copy address", "", true).clicked() {
            ui.ctx().copy_text(target.to_owned());
            ui.close();
        }
        self.move_menu(ui, &[id]);
        ui.separator();
        if menu_item(ui, Some(Icon::Delete), "Delete", "", true).clicked() {
            self.modal = Some(Modal::ConfirmDeleteSessions(vec![id]));
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers::COMMAND;
    const SHIFT: Modifiers = Modifiers::SHIFT;

    #[test]
    fn files_sidebar_is_only_available_outside_file_browser_tabs() {
        use crate::session::Presentation;

        for kind in [SessionType::S3, SessionType::Sftp, SessionType::Ftp, SessionType::File] {
            let files_in_main = kind.presentation() == Presentation::FileBrowser;
            assert!(!SidebarTab::Sftp.available(files_in_main), "{kind:?}");
            assert!(SidebarTab::Sessions.available(files_in_main), "{kind:?}");
        }
        let files_in_main = SessionType::Ssh.presentation() == Presentation::FileBrowser;
        assert!(SidebarTab::Sftp.available(files_in_main));
        assert!(SidebarTab::Sessions.available(files_in_main));
    }

    #[test]
    fn clicks_build_a_multi_selection() {
        let ids: Vec<Uuid> = (0..5).map(|_| Uuid::new_v4()).collect();
        let mut sel = TreeSelection::folder("Prod");

        sel.click(ids[1], PLAIN, &ids);
        assert_eq!(sel, TreeSelection::session(ids[1]), "a plain click selects one session and drops the folder");

        sel.click(ids[3], CTRL, &ids);
        assert_eq!(sel.sessions, [ids[1], ids[3]]);
        sel.click(ids[1], CTRL, &ids);
        assert_eq!(sel.sessions, [ids[3]], "Ctrl+click removes a selected session");
        assert_eq!(sel.anchor, Some(ids[1]), "and, like Explorer, moves the anchor there");

        // Shift selects from the last Ctrl/plain click, both up and down the tree.
        sel.click(ids[3], PLAIN, &ids);
        sel.click(ids[0], SHIFT, &ids);
        assert_eq!(sel.sessions, [ids[0], ids[1], ids[2], ids[3]]);
        sel.click(ids[4], SHIFT, &ids);
        assert_eq!(sel.sessions, [ids[3], ids[4]], "the range is redrawn from the same anchor");

        sel.click(ids[0], PLAIN, &ids);
        sel.click(ids[3], CTRL | SHIFT, &ids);
        assert_eq!(sel.sessions, [ids[0], ids[1], ids[2], ids[3]]);
        sel.click(ids[4], CTRL, &ids);
        sel.click(ids[4], CTRL | SHIFT, &ids);
        assert_eq!(sel.sessions.len(), 5, "Ctrl+Shift adds a range without dropping anything");
    }

    #[test]
    fn shift_click_without_a_visible_anchor_selects_one() {
        let ids: Vec<Uuid> = (0..3).map(|_| Uuid::new_v4()).collect();
        let mut sel = TreeSelection::default();
        sel.click(ids[2], SHIFT, &ids);
        assert_eq!(sel, TreeSelection::session(ids[2]));
        // The anchor is inside a folder that has since been closed.
        let mut sel = TreeSelection::session(Uuid::new_v4());
        sel.click(ids[0], SHIFT, &ids);
        assert_eq!(sel, TreeSelection::session(ids[0]));
    }
}
