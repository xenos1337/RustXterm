//! Per-session status / remote-monitoring bar under SSH terminals.

mod disks;

use super::*;
use super::toolbar::{hover_active, paint_glyph, paint_icon, state_color, Glyph};
use crate::motion;
use crate::backend::MonitorStats;
use egui::{pos2, Pos2};
use std::collections::VecDeque;

/// CPU samples kept for the sparkline (one every ~2 s).
const CPU_SAMPLES: usize = 40;
const SEGMENT_GAP: f32 = 16.0;
const SPARK_W: f32 = 40.0;

/// Recent CPU usage of one tab, for the sparkline.
#[derive(Default)]
pub(super) struct CpuHistory {
    last: Option<MonitorStats>,
    samples: VecDeque<f32>,
}

/// "1,65" — MobaXterm prints decimals with a comma.
fn decimal(value: f64) -> String {
    format!("{value:.2}").replace('.', ",")
}

/// "1,64 GB / 7,55 GB"
pub(super) fn format_memory(used: u64, total: u64) -> String {
    const GB: f64 = (1u64 << 30) as f64;
    const MB: f64 = (1u64 << 20) as f64;
    if total as f64 >= GB {
        format!("{} GB / {} GB", decimal(used as f64 / GB), decimal(total as f64 / GB))
    } else {
        format!("{:.0} MB / {:.0} MB", used as f64 / MB, total as f64 / MB)
    }
}

/// Bytes per second as MobaXterm's "0,02 Mb/s" (megabits).
pub(super) fn format_rate(bytes_per_sec: f64) -> String {
    format!("{} Mb/s", decimal(bytes_per_sec.max(0.0) * 8.0 / 1_000_000.0))
}

/// "12 min", "24 hours", "45 days".
pub(super) fn format_uptime_long(secs: u64) -> String {
    let plural = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    if secs < 3600 {
        format!("{} min", secs / 60)
    } else if secs < 48 * 3600 {
        plural(secs / 3600, "hour")
    } else {
        plural(secs / 86_400, "day")
    }
}

/// `TEXT_DIM`, or `WARN` / `BAD` past the thresholds.
fn level(value: f64, warn: f64, bad: f64) -> Color32 {
    if value >= bad {
        theme::BAD()
    } else if value >= warn {
        theme::WARN()
    } else {
        theme::TEXT_DIM()
    }
}

/// Lays out the segments left to right; they are separated by space, not boxes.
struct Segments<'a> {
    ui: &'a mut Ui,
    bar: Rect,
    limit: f32,
    x: f32,
}

impl Segments<'_> {
    fn add(&mut self, glyph: Option<Glyph>, text: &str, color: Color32, tip: Option<String>) {
        let Some(rect) = self.paint(glyph, text, color) else { return };
        if let Some(tip) = tip {
            self.ui
                .interact(rect, Id::unique(("status-segment", rect.left() as i32)), Sense::hover())
                .on_hover_text(tip);
        }
    }

    fn paint(&mut self, glyph: Option<Glyph>, text: &str, color: Color32) -> Option<Rect> {
        let galley = self.ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(theme::FONT_SMALL), color);
        let icon_w = if glyph.is_some() { 19.0 } else { 0.0 };
        let rect = Rect::from_min_max(pos2(self.x, self.bar.top()), pos2(self.x + icon_w + galley.size().x, self.bar.bottom()));
        if rect.right() > self.limit {
            return None;
        }
        let painter = self.ui.painter();
        if let Some(glyph) = glyph {
            let size = theme::ICON_SMALL - 1.0;
            let icon = Rect::from_center_size(pos2(rect.left() + 7.0, rect.center().y), vec2(size, size));
            let icon_color = if color == theme::TEXT() { theme::TEXT_DIM() } else { color };
            paint_glyph(painter, glyph, icon, icon_color);
        }
        painter.galley(pos2(rect.left() + icon_w, rect.center().y - galley.size().y / 2.0), galley, color);
        self.x = rect.right() + SEGMENT_GAP;
        Some(rect)
    }

    /// CPU history as a thin accent line with a faint fill.
    fn sparkline(&mut self, samples: &VecDeque<f32>) {
        let rect = Rect::from_min_size(pos2(self.x - SEGMENT_GAP + 7.0, self.bar.center().y - 6.0), vec2(SPARK_W, 12.0));
        if rect.right() > self.limit || samples.is_empty() {
            return;
        }
        let painter = self.ui.painter();
        let step = rect.width() / (CPU_SAMPLES - 1) as f32;
        let start = rect.right() - step * (samples.len() - 1) as f32;
        let points: Vec<Pos2> = samples
            .iter()
            .enumerate()
            .map(|(i, v)| pos2(start + i as f32 * step, rect.bottom() - rect.height() * (v / 100.0).clamp(0.02, 1.0)))
            .collect();
        painter.hline(rect.x_range(), rect.bottom() + 0.5, Stroke::new(1.0, theme::BORDER()));
        if points.len() > 1 {
            let mut mesh = egui::Mesh::default();
            let fill = theme::ACCENT().gamma_multiply(0.18);
            for p in &points {
                mesh.colored_vertex(*p, fill);
                mesh.colored_vertex(pos2(p.x, rect.bottom()), fill);
            }
            for i in 0..points.len() as u32 - 1 {
                let k = i * 2;
                mesh.add_triangle(k, k + 1, k + 2);
                mesh.add_triangle(k + 1, k + 2, k + 3);
            }
            painter.add(egui::Shape::mesh(mesh));
            painter.add(egui::Shape::line(points, Stroke::new(1.25, theme::ACCENT())));
        } else {
            painter.circle_filled(points[0], 1.5, theme::ACCENT());
        }
        self.x = rect.right() + SEGMENT_GAP;
    }
}

impl RustXtermApp {
    /// Record new remote-monitoring CPU samples (one per stats block) for every tab.
    pub(super) fn update_cpu_history(&mut self) {
        let ids: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        self.cpu_history.retain(|id, _| ids.contains(id));
        for tab in &self.tabs {
            let Some(t) = tab.term() else { continue };
            let Some(stats) = t.status.lock().monitor.clone() else { continue };
            let history = self.cpu_history.entry(tab.id).or_default();
            if history.last.as_ref() == Some(&stats) {
                continue;
            }
            if let Some(cpu) = stats.cpu_percent {
                history.samples.push_back(cpu);
                while history.samples.len() > CPU_SAMPLES {
                    history.samples.pop_front();
                }
            }
            history.last = Some(stats);
        }
    }

    /// Status/monitoring bar under an SSH terminal: connection, host, CPU (+ history),
    /// memory, network, uptime, user, disk and a close button. Allocates a
    /// `theme::STATUS_BAR_H` row in `ui`; draws nothing for other session types.
    pub(super) fn session_status_bar(&mut self, ui: &mut Ui, tab_idx: usize) {
        let Some(tab) = self.tabs.get(tab_idx) else { return };
        let Some(t) = tab.term() else { return };
        let SessionKind::Ssh(params) = &t.session.kind else { return };
        if t.sftp_only {
            return;
        }
        let tab_id = tab.id;
        let (state, monitor, monitoring, tunnels) = {
            let s = t.status.lock();
            (s.state.clone(), s.monitor.clone(), *s.monitoring.borrow(), s.forwards.len())
        };
        let logging = t.terminal.is_logging();
        let user = params.username.trim().to_owned();
        let host = params.host.trim().to_owned();
        let ty = t.session.session_type();
        let target = t.session.target_label();

        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), theme::STATUS_BAR_H), Sense::hover());
        ui.painter().rect_filled(bar, 0.0, theme::BG_SURFACE());
        let close_rect = Rect::from_center_size(pos2(bar.right() - 14.0, bar.center().y), vec2(20.0, 20.0));

        // Connection state dot (its colour fades) + session icon + host name.
        let dot = state_color(ui, Id::unique(("status-dot", tab_id)), &state);
        let painter = ui.painter();
        painter.circle_filled(pos2(bar.left() + 12.0, bar.center().y), 2.75, dot);
        let size = theme::ICON_SMALL - 1.0;
        paint_icon(
            painter,
            crate::icons::for_session(ty),
            Rect::from_center_size(pos2(bar.left() + 27.0, bar.center().y), vec2(size, size)),
            theme::session_tint(ty),
        );
        let mut seg = Segments {
            ui,
            bar,
            limit: close_rect.left() - 8.0,
            x: bar.left() + 38.0,
        };
        match &monitor {
            Some(m) => {
                let name = if m.hostname.is_empty() { host.clone() } else { m.hostname.clone() };
                seg.add(None, &name, theme::TEXT(), Some(target));
                if let Some(cpu) = m.cpu_percent {
                    let tip = if m.load.is_empty() {
                        "CPU usage".to_owned()
                    } else {
                        format!("CPU usage — load average {}", m.load)
                    };
                    seg.add(Some(Glyph::Cpu), &format!("{cpu:.0}%"), level(cpu as f64, 70.0, 90.0), Some(tip));
                    let empty = VecDeque::new();
                    let samples = self.cpu_history.get(&tab_id).map(|h| &h.samples).unwrap_or(&empty);
                    seg.sparkline(samples);
                }
                if m.mem_total > 0 {
                    let pct = m.mem_used as f64 / m.mem_total as f64 * 100.0;
                    let tip = format!("Memory: {} of {} used ({pct:.0}%)", format_size(m.mem_used), format_size(m.mem_total));
                    seg.add(Some(Glyph::Memory), &format_memory(m.mem_used, m.mem_total), level(pct, 80.0, 92.0), Some(tip));
                }
                if let Some(up) = m.net_tx_rate {
                    seg.add(Some(Glyph::ArrowUp), &format_rate(up), theme::TEXT_DIM(), Some("Upload".into()));
                }
                if let Some(down) = m.net_rx_rate {
                    seg.add(Some(Glyph::ArrowDown), &format_rate(down), theme::TEXT_DIM(), Some("Download".into()));
                }
                if let Some(up) = m.uptime_secs {
                    let tip = format!("Uptime {}", format_uptime(up));
                    seg.add(Some(Glyph::Clock), &format_uptime_long(up), theme::TEXT_DIM(), Some(tip));
                }
                let who = if user.is_empty() {
                    m.users.map(|n| format!("{n} users")).unwrap_or_default()
                } else {
                    user.clone()
                };
                if !who.is_empty() {
                    let tip = m.users.map(|n| format!("{n} user(s) logged in"));
                    seg.add(Some(Glyph::User), &who, theme::TEXT_DIM(), tip);
                }
                seg.disk_usage(tab_id, m);
            }
            None => {
                seg.add(None, &host, theme::TEXT(), Some(target));
                let (label, color) = match &state {
                    ConnState::Connecting => ("Connecting…", theme::WARN()),
                    ConnState::Connected if monitoring => ("Waiting for remote monitoring…", theme::TEXT_MUTED()),
                    ConnState::Connected => ("Connected", theme::TEXT_MUTED()),
                    ConnState::Disconnected(_) => ("Session stopped", theme::BAD()),
                };
                seg.add(None, label, color, None);
            }
        }
        if tunnels > 0 {
            let label = format!("{tunnels} tunnel{}", if tunnels == 1 { "" } else { "s" });
            seg.add(Some(Glyph::Link), &label, theme::TEXT_DIM(), Some("Active SSH tunnels".into()));
        }
        if logging {
            seg.add(None, "● REC", theme::BAD(), Some("Terminal output is being logged".into()));
        }

        let ui = seg.ui;
        let close_id = Id::unique(("status-close", tab_id));
        let close = ui.interact(close_rect, close_id, Sense::click());
        let (hover, _) = hover_active(ui, close_id, close.hovered(), false);
        if hover > 0.0 {
            ui.painter()
                .rect_filled(close_rect, theme::RADIUS_CONTROL, theme::BAD().gamma_multiply(0.2 * hover));
        }
        let glyph = Rect::from_center_size(close_rect.center(), vec2(theme::ICON_SMALL, theme::ICON_SMALL));
        paint_glyph(ui.painter(), Glyph::Close, glyph, motion::mix(theme::TEXT_DIM(), theme::BAD(), hover));
        if close.on_hover_text("Close session").clicked() {
            self.pending.push(Action::CloseTab(tab_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobaxterm_style_values() {
        assert_eq!(format_memory(1_771_674_009, 8_106_127_360), "1,65 GB / 7,55 GB");
        assert_eq!(format_memory(300 << 20, 900 << 20), "300 MB / 900 MB");
        assert_eq!(format_rate(2_500.0), "0,02 Mb/s");
        assert_eq!(format_rate(0.0), "0,00 Mb/s");
        assert_eq!(format_uptime_long(125), "2 min");
        assert_eq!(format_uptime_long(3600), "1 hour");
        assert_eq!(format_uptime_long(24 * 3600 + 120), "24 hours");
        assert_eq!(format_uptime_long(45 * 86_400), "45 days");
    }

    #[test]
    fn thresholds_pick_status_colors() {
        assert_eq!(level(10.0, 70.0, 90.0), theme::TEXT_DIM());
        assert_eq!(level(75.0, 70.0, 90.0), theme::WARN());
        assert_eq!(level(95.0, 70.0, 90.0), theme::BAD());
    }
}
