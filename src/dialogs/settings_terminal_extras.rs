//! Settings → Terminal: look & feel options (smooth cursor, scrolling, spacing, ...).

use egui::{RichText, Ui};

use super::widgets;
use crate::config::{ScrollbarMode, Settings, DEFAULT_WORD_SEPARATORS};
use crate::theme;
use crate::ui_kit::{self, Slider};

/// Width of the label column, so the sections line up.
const LABEL_W: f32 = 120.0;

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::TEXT_MUTED()));
}

fn section(ui: &mut Ui, title: &str, id: &str, rows: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    widgets::section_title(ui, title);
    egui::Grid::new(id).num_columns(2).min_col_width(LABEL_W).spacing([12.0, 8.0]).show(ui, rows);
}

/// The cursor colour the palette (or the theme) would use.
fn palette_cursor(s: &Settings) -> [u8; 3] {
    s.terminal_follows_theme
        .then(|| theme::terminal_palette(&s.ui_theme).map(|p| p.cursor))
        .flatten()
        .unwrap_or(s.palette.cursor)
}

/// Extra sections shown at the end of the Settings dialog's Terminal page.
pub fn terminal_extras(ui: &mut Ui, s: &mut Settings) {
    section(ui, "Cursor", "term-extras-cursor", |ui| {
        ui.label("Motion");
        ui.vertical(|ui| {
            ui_kit::switch(ui, &mut s.smooth_cursor, "Smooth cursor");
            hint(ui, "Glides to the next cell while typing; a blinking cursor fades.");
        });
        ui.end_row();

        ui.label("Colour");
        ui.horizontal(|ui| {
            let mut custom = s.cursor_color.is_some();
            if ui_kit::segmented(ui, "cursor-colour-mode", &mut custom, &[(false, "Palette default"), (true, "Custom")])
                .changed()
            {
                s.cursor_color = custom.then(|| palette_cursor(s));
            }
            match &mut s.cursor_color {
                Some(rgb) => {
                    ui.color_edit_button_srgb(rgb);
                }
                None => {
                    let mut shown = palette_cursor(s);
                    ui.add_enabled_ui(false, |ui| ui.color_edit_button_srgb(&mut shown));
                }
            }
        });
        ui.end_row();

        ui.label("Thickness");
        ui.vertical(|ui| {
            ui.add(Slider::new(&mut s.cursor_thickness, 1.0..=6.0).step_by(0.5).suffix("px"));
            hint(ui, "Beam and underline cursors.");
        });
        ui.end_row();
    });

    section(ui, "Scrolling", "term-extras-scrolling", |ui| {
        ui.label("Mouse wheel");
        ui.vertical(|ui| {
            ui_kit::switch(ui, &mut s.smooth_scrolling, "Smooth scrolling");
            ui.add(Slider::new(&mut s.wheel_scroll_lines, 1..=20).suffix("lines per notch"));
        });
        ui.end_row();

        ui.label("Scrollbar");
        ui.vertical(|ui| {
            ui_kit::segmented(
                ui,
                "scrollbar-mode",
                &mut s.scrollbar,
                &[(ScrollbarMode::Auto, "Auto"), (ScrollbarMode::Always, "Always"), (ScrollbarMode::Never, "Never")],
            );
            hint(ui, "Auto shows it while scrolled back or when the pointer is over it.");
        });
        ui.end_row();

        ui.label("Jump to bottom");
        ui.vertical(|ui| {
            ui_kit::switch(ui, &mut s.scroll_on_keypress, "When typing");
            ui_kit::switch(ui, &mut s.scroll_on_output, "On new output");
        });
        ui.end_row();
    });

    section(ui, "Text", "term-extras-text", |ui| {
        ui.label("Line height");
        ui.add(Slider::new(&mut s.line_height, 0.8..=2.0).step_by(0.05).suffix("×"));
        ui.end_row();

        ui.label("Letter spacing");
        ui.add(Slider::new(&mut s.letter_spacing, -2.0..=10.0).step_by(0.5).suffix("px"));
        ui.end_row();
    });

    section(ui, "Selection & clipboard", "term-extras-selection", |ui| {
        ui.label("Word separators");
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui_kit::input(
                    ui,
                    egui::TextEdit::singleline(&mut s.word_separators)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(200.0),
                );
                if s.word_separators != DEFAULT_WORD_SEPARATORS && ui.link("Reset").clicked() {
                    s.word_separators = DEFAULT_WORD_SEPARATORS.into();
                }
            });
            hint(ui, "Double-click stops at these and at spaces; links are selected whole.");
        });
        ui.end_row();

        ui.label("Copy");
        ui_kit::switch(ui, &mut s.trim_trailing_whitespace, "Trim trailing spaces from copied lines");
        ui.end_row();

        ui.label("Middle click");
        ui_kit::switch(ui, &mut s.middle_click_paste, "Paste with the middle button");
        ui.end_row();
    });

    section(ui, "Bell", "term-extras-bell", |ui| {
        ui.label("Sound");
        ui_kit::switch(ui, &mut s.bell_sound, "Play the system sound");
        ui.end_row();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_sections_render_without_changing_anything() {
        let ctx = egui::Context::default();
        let mut s = Settings::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 1400.0))),
            ..Default::default()
        };
        let mut used = egui::Rect::NOTHING;
        ctx.run_ui(input, |ui| {
            terminal_extras(ui, &mut s);
            used = ui.min_rect();
        })
        .drop_without_applying_deltas();
        assert_eq!(s, Settings::default());
        assert!(used.height() > 300.0, "{used:?}");
    }

    #[test]
    fn custom_cursor_colour_starts_from_the_palette() {
        let s = Settings { terminal_follows_theme: false, ..Settings::default() };
        assert_eq!(palette_cursor(&s), s.palette.cursor);
    }
}
