//! Mounted filesystems from the current SSH monitor sample.

use super::*;
use crate::backend::monitor::DiskUsage;

const ROW_H: f32 = 60.0;
const INSET: f32 = 8.0;
const WARN: u32 = 80;
const LOW: u32 = 90;

impl Segments<'_> {
    pub(super) fn disk_usage(&mut self, tab_id: u64, stats: &MonitorStats) {
        let Some(first) = stats.disks.first() else { return };
        let (label, percent) = match stats.disk_percent {
            Some(p) => (format!("/: {p}%"), p),
            None => (format!("Disks: {}%", first.percent), first.percent),
        };
        let color = level(percent as f64, WARN as f64, LOW as f64);
        let Some(rect) = self.paint(Some(Glyph::Disk), &label, color) else { return };
        let response = self.ui.interact(rect, Id::unique(("status-disks", tab_id)), Sense::hover());
        // A regular egui tooltip closes on wheel input. Use its normal hover
        // delay, then keep the panel open across the gap and while scrolling.
        let popup = egui::Popup::from_response(&response).kind(egui::PopupKind::Tooltip).gap(2.0);
        let ctx = self.ui.ctx();
        let over_panel = ctx.read_response(popup.get_id()).is_some_and(|panel| {
            ctx.pointer_hover_pos().is_some_and(|pos| panel.rect.expand(2.0).contains(pos))
        });
        if !over_panel && !egui::Tooltip::should_show_tooltip(&response, false) {
            return;
        }
        let screen = ctx.content_rect();
        let width = (screen.width() - 32.0).clamp(160.0, 320.0);
        let room = (rect.top() - screen.top()).max(screen.bottom() - rect.bottom());
        popup.width(width).show(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            header(ui, stats.disks.len());
            egui::ScrollArea::vertical()
                .max_height((room - 64.0).clamp(ROW_H, 6.0 * ROW_H))
                .min_scrolled_height(ROW_H)
                .show_rows(ui, ROW_H, stats.disks.len(), |ui, rows| {
                    for disk in &stats.disks[rows] {
                        row(ui, disk);
                    }
                });
        });
    }
}

fn header(ui: &mut Ui, count: usize) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    let p = ui.painter();
    let left = rect.left_center() + vec2(INSET, 0.0);
    let icon = Rect::from_center_size(left + vec2(7.0, 0.0), vec2(theme::ICON_SMALL, theme::ICON_SMALL));
    paint_glyph(p, Glyph::Disk, icon, theme::ACCENT());
    let title = FontId::proportional(theme::FONT_BODY);
    p.text(left + vec2(21.0, 0.0), Align2::LEFT_CENTER, "Disk usage", title, theme::TEXT());
    let count = if count == 1 { "1 volume".into() } else { format!("{count} volumes") };
    let small = FontId::proportional(theme::FONT_SMALL);
    p.text(rect.right_center() - vec2(INSET, 0.0), Align2::RIGHT_CENTER, count, small, theme::TEXT_DIM());
    p.hline(rect.shrink(INSET).x_range(), rect.bottom(), Stroke::new(1.0, theme::BORDER()));
}

// df rounds percentages up. A disk reported at 100% can still have free space.
fn pressure(disk: &DiskUsage) -> (Color32, &'static str) {
    match disk.percent {
        _ if disk.available == 0 => (theme::BAD(), "Full · "),
        _ if disk.used == 0 => (theme::GOOD(), "Empty · "),
        LOW.. => (theme::BAD(), "Low space · "),
        WARN.. => (theme::WARN(), ""),
        _ => (theme::GOOD(), ""),
    }
}

fn row(ui: &mut Ui, disk: &DiskUsage) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let rect = rect.shrink2(vec2(INSET, 0.0));
    let p = ui.painter();
    let small = FontId::proportional(theme::FONT_SMALL);
    let (color, state) = pressure(disk);
    let tag = p.layout_no_wrap(format!("{state}{}%", disk.percent), small.clone(), color);
    let badge = Rect::from_min_size(
        rect.right_top() + vec2(-tag.size().x - 12.0, 7.0),
        vec2(tag.size().x + 12.0, 18.0),
    );
    p.rect_filled(badge, theme::RADIUS_CONTROL, color.gamma_multiply(0.13));
    p.galley(badge.center() - tag.size() * 0.5, tag, color);

    let mut name = egui::text::LayoutJob::simple_singleline(
        disk.mount.clone(), FontId::proportional(theme::FONT_BODY), theme::TEXT(),
    );
    name.append(&disk.source, 8.0, egui::TextFormat::simple(small.clone(), theme::TEXT_DIM()));
    name.wrap = egui::text::TextWrapping::truncate_at_width((badge.left() - rect.left() - 8.0).max(1.0));
    let name = p.layout_job(name);
    let pos = rect.left_top() + vec2(0.0, 16.0 - name.size().y * 0.5);
    if name.elided {
        response.on_hover_text(format!("{}\n{}", disk.mount, disk.source));
    }
    p.galley(pos, name, theme::TEXT());

    let track = Rect::from_min_size(rect.left_top() + vec2(0.0, 29.0), vec2(rect.width(), 5.0));
    p.rect_filled(track, 3.0, theme::BG_BASE());
    if disk.percent > 0 {
        let width = track.width() * disk.percent.min(100) as f32 / 100.0;
        p.rect_filled(Rect::from_min_size(track.min, vec2(width, track.height())), 3.0, color);
    }
    let free = format!("{} free", format_size(disk.available));
    let used = format!("{} of {} used", format_size(disk.used), format_size(disk.total));
    let baseline = rect.top() + 46.0;
    let free = p.text(pos2(rect.right(), baseline), Align2::RIGHT_CENTER, free, small.clone(), theme::TEXT());
    let mut used = egui::text::LayoutJob::simple_singleline(used, small, theme::TEXT_DIM());
    used.wrap = egui::text::TextWrapping::truncate_at_width((free.left() - rect.left() - 8.0).max(1.0));
    let used = p.layout_job(used);
    p.galley(pos2(rect.left(), baseline - used.size().y * 0.5), used, theme::TEXT_DIM());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_badges_use_capacity_and_pressure() {
        let mut disk = DiskUsage {
            mount: "/".into(), source: "/dev/example".into(),
            total: 1000, used: 0, available: 1000, percent: 0,
        };
        for (used, percent, color, label) in [
            (0, 0, theme::GOOD(), "Empty · "),
            (790, 79, theme::GOOD(), ""),
            (800, 80, theme::WARN(), ""),
            (900, 90, theme::BAD(), "Low space · "),
            (999, 100, theme::BAD(), "Low space · "),
            (1000, 100, theme::BAD(), "Full · "),
        ] {
            disk.used = used;
            disk.available = disk.total - used;
            disk.percent = percent;
            assert_eq!(pressure(&disk), (color, label));
        }
    }
}
