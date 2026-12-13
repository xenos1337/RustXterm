//! The Settings dialog. Edits a draft copy of [`Settings`]; appearance changes
//! preview live and Cancel restores the original.

use egui::{pos2, vec2, Rect, RichText, Sense, Stroke, StrokeKind, Ui};

use super::modal;
use super::widgets;
use crate::config::{
    CursorStyleSetting, DefaultShell, HighlightRules, HostKeyPolicy, Palette, PasswordPolicy, RemoteClipboard, Settings, SshProtection,
};
use crate::fonts;
use crate::icons::Icon;
use crate::ui_kit::{self, ComboBox, NumberInput, Slider};
use crate::{motion, theme};

/// Size of the settings dialog (clamped to the window).
const DIALOG_SIZE: egui::Vec2 = egui::vec2(700.0, 560.0);
/// Theme picker cards.
const THEME_CARD: egui::Vec2 = egui::vec2(148.0, 92.0);
/// Icon pack picker cards.
const PACK_CARD: egui::Vec2 = egui::vec2(200.0, 64.0);
/// Icons shown on an icon pack card.
const PACK_SAMPLES: [Icon; 6] = [Icon::Ssh, Icon::Folder, Icon::Split, Icon::Settings, Icon::Upload, Icon::Shell];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Appearance,
    Terminal,
    Keyboard,
    Colors,
    Ssh,
}

pub enum SettingsOutcome {
    /// `original` is the settings the dialog was opened with, `edited` the result:
    /// fields that differ between the two are the ones the user changed.
    Apply { original: Box<Settings>, edited: Box<Settings> },
    Cancel,
}

pub struct SettingsDialog {
    original: Settings,
    draft: Settings,
    tab: Tab,
    fonts: Vec<(String, Option<std::path::PathBuf>)>,
    font_error: Option<String>,
    themes: Vec<theme::ThemeInfo>,
    packs: Vec<crate::icons::IconPackInfo>,
}

fn unusable_font_message(font: &str) -> String {
    format!("Can't use \"{font}\": not a readable TrueType/OpenType font.")
}

/// A muted one-line explanation under a setting.
fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::TEXT_MUTED()));
}

/// Sample output in the Colors preview, highlighted by the same code as the terminal.
const PREVIEW_LINES: [&str; 3] = [
    "Build failed: 2 warnings, tests passed",
    r#"192.0.2.10 - "GET /images/logo.png HTTP/1.1" 404 512 "https://example.com/""#,
    "POST /login 500 from fe80::1c2d:3eff:fe4a:5b6c",
];

/// One line of sample output in `palette`, highlighted with `rules` like the terminal does.
fn preview_line(ui: &mut Ui, line: &str, palette: &Palette, rules: Option<HighlightRules>, font: &egui::FontId) {
    let chars: Vec<char> = line.chars().collect();
    let spans = rules.map(|r| crate::terminal::highlight::find(&chars, r)).unwrap_or_default();
    let mut job = egui::text::LayoutJob::default();
    let mut add = |range: std::ops::Range<usize>, rgb: [u8; 3]| {
        let text: String = chars[range].iter().collect();
        job.append(&text, 0.0, egui::TextFormat::simple(font.clone(), theme::rgb(rgb)));
    };
    let mut at = 0;
    for span in spans {
        add(at..span.start, palette.foreground);
        add(span.start..span.end, palette.ansi[span.kind.ansi_index(palette.background)]);
        at = span.end;
    }
    add(at..chars.len(), palette.foreground);
    ui.label(job);
}

/// Terminal colour schemes to choose from: the colours of every UI theme, then the
/// classic schemes (MobaXterm, Monokai, ...). A name shared by both appears once.
fn terminal_schemes() -> Vec<Palette> {
    let mut schemes = theme::terminal_palettes();
    for preset in Palette::presets() {
        if !schemes.iter().any(|p| p.name == preset.name) {
            schemes.push(preset);
        }
    }
    schemes
}

impl SettingsDialog {
    pub fn new(settings: &Settings) -> Self {
        let font_error = (!fonts::font_file_is_usable(&settings.font_name)).then(|| {
            format!(
                "{} The built-in font is used instead.",
                unusable_font_message(&settings.font_name)
            )
        });
        SettingsDialog {
            original: settings.clone(),
            draft: settings.clone(),
            tab: Tab::General,
            fonts: fonts::available_fonts(),
            font_error,
            themes: theme::themes(),
            packs: crate::icons::packs(),
        }
    }

    /// Select a terminal font, keeping the current one if the new one can't be loaded.
    fn pick_font(&mut self, font: String) {
        if fonts::font_file_is_usable(&font) {
            self.draft.font_name = font;
            self.font_error = None;
        } else {
            self.font_error = Some(format!(
                "{} Keeping \"{}\".",
                unusable_font_message(&font),
                self.draft.font_name
            ));
        }
    }

    /// The settings to apply, or `None` (with the problem shown) if they can't be.
    fn validated(&mut self) -> Option<Settings> {
        // Only a newly chosen font needs checking: the current one, even if it can't
        // be loaded, already falls back to the built-in font.
        if self.draft.font_name != self.original.font_name
            && !fonts::font_file_is_usable(&self.draft.font_name)
        {
            self.font_error = Some(unusable_font_message(&self.draft.font_name));
            self.tab = Tab::Terminal;
            return None;
        }
        let mut s = self.draft.clone();
        s.sanitize();
        Some(s)
    }

    /// The settings being edited, for the app to show colour changes in open terminals.
    pub fn draft(&self) -> &Settings {
        &self.draft
    }

    /// Show the drafted theme, accent and icon pack right away (Cancel restores).
    fn preview(&mut self, ctx: &egui::Context) {
        theme::set_theme(&self.draft.ui_theme, self.draft.accent_override);
        crate::icons::set_pack(&self.draft.icon_pack);
        theme::apply(ctx);
        if self.draft.terminal_follows_theme
            && let Some(p) = theme::terminal_palette(&theme::current_name())
        {
            self.draft.palette = p;
        }
    }

    fn general(&mut self, ui: &mut Ui) {
        let s = &mut self.draft;
        egui::Grid::new("general").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Default local shell");
            ComboBox::from_id_salt("default-shell")
                .selected_text(s.default_shell.label())
                .width(240.0)
                .show_ui(ui, |ui| {
                    for &sh in DefaultShell::available() {
                        ui_kit::combo_value(ui, &mut s.default_shell, sh, sh.label());
                    }
                });
            ui.end_row();

            ui.label("User interface zoom");
            ui.add(Slider::new(&mut s.ui_zoom, 0.75..=2.0).step_by(0.05).width(180.0));
            ui.end_row();

            ui.label("Animations");
            ui_kit::switch(ui, &mut s.reduce_motion, "Reduce motion").on_hover_text("Turn off interface animations");
            ui.end_row();

            ui.label("On exit");
            ui_kit::switch(ui, &mut s.confirm_exit, "Confirm before closing with running sessions");
            ui.end_row();

            ui.label("On start");
            ui_kit::switch(ui, &mut s.restore_sessions_on_start, "Reopen the saved sessions that were open at exit");
            ui.end_row();

            ui.label("Post-quantum TLS");
            ui.vertical(|ui| {
                ui_kit::switch(ui, &mut s.require_hybrid_tls, "Require hybrid TLS for FTPS, S3 and updates");
                hint(ui, if s.require_hybrid_tls {
                    "TLS 1.3 with X25519MLKEM768 only. Blocks plain FTP and HTTP."
                } else {
                    "Prefer X25519MLKEM768. Allow classical fallback."
                });
            });
            ui.end_row();

            ui.label("Updates");
            ui.vertical(|ui| {
                ui_kit::switch(ui, &mut s.check_for_updates, "Check GitHub for a new version once a day");
                ui_kit::switch(ui, &mut s.auto_update, "Download and install new versions automatically")
                    .on_hover_text("The new version runs the next time RustXterm starts; Home offers to restart right away");
            });
            ui.end_row();

            ui.label("Session logs");
            ui.vertical(|ui| {
                ui_kit::switch(ui, &mut s.log_sessions, "Log terminal output of every session to files");
                ui.horizontal(|ui| {
                    let enabled = s.log_sessions;
                    ui.add_enabled_ui(enabled, |ui| {
                        ui_kit::input(ui, egui::TextEdit::singleline(&mut s.log_dir).desired_width(280.0));
                    });
                    if ui.add_enabled_ui(enabled, |ui| widgets::secondary_button(ui, "Browse…")).inner.clicked()
                        && let Some(d) = rfd::FileDialog::new().set_title("Session logs folder").pick_folder()
                    {
                        s.log_dir = d.to_string_lossy().into_owned();
                    }
                });
            });
            ui.end_row();

            ui.label("VNC viewer");
            ui.vertical(|ui| {
                ui_kit::input(
                    ui,
                    egui::TextEdit::singleline(&mut s.vnc_viewer)
                        .desired_width(340.0)
                        .hint_text(crate::launch::VNC_VIEWER_EXAMPLE),
                );
                hint(ui, crate::launch::VNC_VIEWER_HINT);
            });
            ui.end_row();
        });
    }

    /// One theme in the picker: a mini mock-up of the window in its colours.
    fn theme_card(ui: &mut Ui, info: &theme::ThemeInfo, selected: bool) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(THEME_CARD, Sense::click());
        let kind = if info.dark { "dark" } else { "light" };
        let response = response.on_hover_text(format!("{} ({kind})", info.name));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let ctx = ui.ctx().clone();
        let hover = motion::toggle(&ctx, response.id.with("hover"), response.hovered(), motion::FAST);
        let on = motion::toggle(&ctx, response.id.with("on"), selected, motion::FAST);
        let c = info.colors;
        let painter = ui.painter();
        let mock = Rect::from_min_size(rect.min, vec2(rect.width(), 62.0));
        // Window: base, with a top bar and sidebar in the surface colour.
        painter.rect_filled(mock, 6.0, c.bg_base);
        let top = Rect::from_min_size(mock.min, vec2(mock.width(), 12.0));
        painter.rect_filled(top, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, c.bg_surface);
        let side = Rect::from_min_max(pos2(mock.left(), top.bottom()), pos2(mock.left() + 30.0, mock.bottom()));
        painter.rect_filled(side, egui::CornerRadius { nw: 0, ne: 0, sw: 6, se: 0 }, c.bg_surface);
        for k in 0..3 {
            let y = side.top() + 8.0 + k as f32 * 9.0;
            let color = if k == 0 { c.accent } else { c.text_dim };
            painter.rect_filled(Rect::from_min_size(pos2(side.left() + 6.0, y), vec2(18.0, 3.0)), 1.5, color);
        }
        // A card with two lines of text and a primary button.
        let card = Rect::from_min_max(pos2(side.right() + 10.0, top.bottom() + 8.0), pos2(mock.right() - 10.0, mock.bottom() - 8.0));
        painter.rect(card, 4.0, c.bg_elevated, Stroke::new(1.0, c.border), StrokeKind::Inside);
        painter.rect_filled(Rect::from_min_size(card.min + vec2(7.0, 7.0), vec2(card.width() * 0.6, 3.0)), 1.5, c.text);
        painter.rect_filled(Rect::from_min_size(card.min + vec2(7.0, 14.0), vec2(card.width() * 0.4, 3.0)), 1.5, c.text_dim);
        let button = Rect::from_min_size(pos2(card.right() - 30.0, card.bottom() - 12.0), vec2(23.0, 7.0));
        painter.rect_filled(button, 3.0, c.accent);
        // Outline: hover, then accent when selected.
        let outline = motion::mix(motion::mix(theme::BORDER(), theme::BORDER_HOVER(), hover), theme::ACCENT(), on);
        painter.rect_stroke(mock, 6.0, Stroke::new(1.0 + on, outline), StrokeKind::Outside);
        let name_color = motion::mix(theme::TEXT_DIM(), theme::TEXT(), hover.max(on));
        let mut job = egui::text::LayoutJob::simple_singleline(info.name.clone(), egui::FontId::proportional(theme::FONT_BODY), name_color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 18.0);
        let galley = painter.layout_job(job);
        painter.galley(pos2(rect.left() + 1.0, mock.bottom() + 8.0), galley, name_color);
        if on > 0.0 {
            let badge = pos2(rect.right() - 7.0, mock.bottom() + 15.0);
            painter.circle_filled(badge, 6.0, theme::ACCENT().gamma_multiply(on));
            let at = |x: f32, y: f32| badge + vec2(x, y);
            painter.add(egui::Shape::line(
                vec![at(-2.8, 0.2), at(-0.8, 2.2), at(2.8, -1.8)],
                Stroke::new(1.5, theme::ON_ACCENT().gamma_multiply(on)),
            ));
        }
        response
    }

    /// One icon pack in the picker: its name and a few icons drawn with it.
    fn pack_card(ui: &mut Ui, pack: &crate::icons::IconPackInfo, selected: bool) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(PACK_CARD, Sense::click());
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let ctx = ui.ctx().clone();
        let hover = motion::toggle(&ctx, response.id.with("hover"), response.hovered(), motion::FAST);
        let on = motion::toggle(&ctx, response.id.with("on"), selected, motion::FAST);
        let painter = ui.painter();
        let fill = motion::mix(theme::INPUT_BG(), theme::BG_HOVER(), hover * 0.6);
        let outline = motion::mix(motion::mix(theme::BORDER(), theme::BORDER_HOVER(), hover), theme::ACCENT(), on);
        painter.rect(rect, theme::RADIUS_CARD, fill, Stroke::new(1.0 + on, outline), StrokeKind::Inside);
        let title = pack.name.clone();
        painter.text(
            rect.min + vec2(12.0, 10.0),
            egui::Align2::LEFT_TOP,
            title,
            egui::FontId::proportional(theme::FONT_BODY),
            theme::TEXT(),
        );
        let size = 16.0;
        for (k, icon) in PACK_SAMPLES.iter().enumerate() {
            let r = Rect::from_min_size(pos2(rect.left() + 12.0 + k as f32 * (size + 12.0), rect.bottom() - 12.0 - size), vec2(size, size));
            crate::icons::paint_with_pack(painter, &pack.id, *icon, r, theme::TEXT_DIM());
        }
        response
    }

    fn appearance(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut changed = false;

        widgets::section_title(ui, "Theme");
        let columns = ((ui.available_width() + 10.0) / (THEME_CARD.x + 10.0)).floor().max(1.0) as usize;
        let mut picked = None;
        egui::Grid::new("theme-cards").spacing([10.0, 10.0]).show(ui, |ui| {
            for (k, info) in self.themes.iter().enumerate() {
                if Self::theme_card(ui, info, info.name == self.draft.ui_theme).clicked() {
                    picked = Some(info.name.clone());
                }
                if (k + 1) % columns == 0 {
                    ui.end_row();
                }
            }
        });
        if let Some(name) = picked {
            self.draft.ui_theme = name;
            changed = true;
        }
        ui.add_space(6.0);
        egui::Grid::new("appearance").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Accent colour");
            ui.horizontal(|ui| {
                let mut custom = self.draft.accent_override.is_some();
                if ui_kit::segmented(ui, "accent-mode", &mut custom, &[(false, "Theme default"), (true, "Custom")]).changed() {
                    self.draft.accent_override = custom.then(|| {
                        let a = theme::ACCENT();
                        [a.r(), a.g(), a.b()]
                    });
                    changed = true;
                }
                if let Some(rgb) = &mut self.draft.accent_override
                    && ui.color_edit_button_srgb(rgb).changed()
                {
                    changed = true;
                }
            });
            ui.end_row();

            ui.label("Terminal colours");
            ui.vertical(|ui| {
                if ui_kit::switch(ui, &mut self.draft.terminal_follows_theme, "Terminal uses the theme's colours").changed() {
                    changed = true;
                }
                if ui.link(RichText::new("Pick other terminal colours on the Colors page").small()).clicked() {
                    self.tab = Tab::Colors;
                }
            });
            ui.end_row();
        });

        ui.add_space(10.0);
        widgets::section_title(ui, "Icons");
        let columns = ((ui.available_width() + 10.0) / (PACK_CARD.x + 10.0)).floor().max(1.0) as usize;
        let mut picked = None;
        egui::Grid::new("pack-cards").spacing([10.0, 10.0]).show(ui, |ui| {
            for (k, pack) in self.packs.iter().enumerate() {
                if Self::pack_card(ui, pack, pack.id == self.draft.icon_pack).clicked() {
                    picked = Some(pack.id.clone());
                }
                if (k + 1) % columns == 0 {
                    ui.end_row();
                }
            }
        });
        if let Some(id) = picked {
            self.draft.icon_pack = id;
            changed = true;
        }

        if changed {
            self.preview(&ctx);
        }
    }

    fn terminal(&mut self, ui: &mut Ui) {
        let s = &mut self.draft;
        let mut picked_font = None;
        egui::Grid::new("terminal").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Font");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ComboBox::from_id_salt("font")
                        .selected_text(s.font_name.clone())
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for (name, _) in &self.fonts {
                                if ui_kit::combo_item(ui, s.font_name == *name, name).clicked() {
                                    picked_font = Some(name.clone());
                                }
                            }
                        });
                    if widgets::secondary_button(ui, "Other font file…").clicked()
                        && let Some(f) = rfd::FileDialog::new()
                            .set_title("Terminal font")
                            .add_filter("Fonts", &["ttf", "otf"])
                            .pick_file()
                    {
                        picked_font = Some(f.to_string_lossy().into_owned());
                    }
                });
                if let Some(err) = &self.font_error {
                    ui.colored_label(theme::BAD(), err);
                }
            });
            ui.end_row();

            ui.label("Font size");
            ui.add(Slider::new(&mut s.font_size, 8.0..=32.0).step_by(0.5).suffix("px"));
            ui.end_row();

            ui.label("Cursor");
            ui.horizontal(|ui| {
                ui_kit::segmented(
                    ui,
                    "cursor-style",
                    &mut s.cursor_style,
                    &[
                        (CursorStyleSetting::Block, "Block"),
                        (CursorStyleSetting::Underline, "Underline"),
                        (CursorStyleSetting::Beam, "Beam"),
                    ],
                );
                ui.add_space(8.0);
                ui_kit::switch(ui, &mut s.cursor_blink, "Blinking");
            });
            ui.end_row();

            ui.label("Scrollback");
            ui.add(NumberInput::new(&mut s.scrollback_lines).range(100..=1_000_000).speed(100).suffix("lines"));
            ui.end_row();

            ui.label("Padding");
            ui.add(Slider::new(&mut s.padding, 0.0..=16.0).step_by(1.0).suffix("px"));
            ui.end_row();

            ui.label("Mouse");
            ui.vertical(|ui| {
                ui_kit::switch(ui, &mut s.copy_on_select, "Copy selected text to the clipboard automatically");
                ui_kit::switch(ui, &mut s.right_click_paste, "Paste with right-click (Ctrl+right-click opens the menu)");
                ui_kit::switch(ui, &mut s.warn_multiline_paste, "Warn before pasting multiple lines");
            });
            ui.end_row();

            ui.label("Remote clipboard");
            ui.vertical(|ui| {
                ui_kit::segmented(
                    ui, "remote-clipboard", &mut s.remote_clipboard,
                    &[(RemoteClipboard::Allow, "Allow"), (RemoteClipboard::Ask, "Ask"), (RemoteClipboard::Block, "Block")],
                );
                hint(ui, "Ask prompts once per session for OSC 52 writes. Reads are always blocked.");
            });
            ui.end_row();

            ui.label("Keyboard");
            ui_kit::switch(ui, &mut s.backspace_sends_ctrl_h, "Backspace sends ^H (instead of DEL)");
            ui.end_row();

            ui.label("Text");
            ui.vertical(|ui| {
                ui_kit::switch(ui, &mut s.bold_as_bright, "Show bold text in bright colors");
                ui_kit::switch(ui, &mut s.visual_bell, "Visual bell (flash)");
            });
            ui.end_row();

            ui.label("Terminal type");
            ui_kit::input(ui, egui::TextEdit::singleline(&mut s.term_type).desired_width(160.0));
            ui.end_row();
        });
        if let Some(font) = picked_font {
            self.pick_font(font);
        }
        ui.add_space(8.0);
        crate::dialogs::settings_terminal_extras::terminal_extras(ui, &mut self.draft);
    }

    fn colors(&mut self, ui: &mut Ui) {
        let s = &mut self.draft;
        ui.horizontal(|ui| {
            ui.label("Terminal colours");
            let mut follows = s.terminal_follows_theme;
            let modes = [(true, "Match the UI theme"), (false, "Own scheme")];
            if ui_kit::segmented(ui, "terminal-colours", &mut follows, &modes).changed() {
                s.terminal_follows_theme = follows;
                if follows && let Some(p) = theme::terminal_palette(&s.ui_theme) {
                    s.palette = p;
                }
            }
        });
        hint(ui, "Picking a scheme or changing a colour below gives the terminal its own colours.");
        ui.add_space(6.0);
        // Any edit here detaches the terminal from the UI theme.
        let before = s.palette.clone();
        ui.horizontal(|ui| {
            ui.label("Scheme");
            ComboBox::from_id_salt("scheme")
                .selected_text(s.palette.name.clone())
                .width(220.0)
                .show_ui(ui, |ui| {
                    for p in terminal_schemes() {
                        if ui_kit::combo_item(ui, s.palette.name == p.name, &p.name).clicked() {
                            s.palette = p;
                        }
                    }
                });
        });
        ui.add_space(6.0);
        egui::Grid::new("colors-main").num_columns(8).spacing([10.0, 6.0]).show(ui, |ui| {
            for (label, color) in [
                ("Foreground", &mut s.palette.foreground),
                ("Background", &mut s.palette.background),
                ("Cursor", &mut s.palette.cursor),
                ("Selection", &mut s.palette.selection),
            ] {
                ui.label(label);
                ui.color_edit_button_srgb(color);
            }
            ui.end_row();
        });
        ui.add_space(6.0);
        let names = ["Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White"];
        egui::Grid::new("colors-ansi").num_columns(9).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("");
            for n in names {
                ui.label(RichText::new(n).small());
            }
            ui.end_row();
            ui.label("Normal");
            for color in &mut s.palette.ansi[..8] {
                ui.color_edit_button_srgb(color);
            }
            ui.end_row();
            ui.label("Bright");
            for color in &mut s.palette.ansi[8..16] {
                ui.color_edit_button_srgb(color);
            }
            ui.end_row();
        });
        if s.palette != before {
            s.terminal_follows_theme = false;
        }
        ui.add_space(8.0);
        ui_kit::switch(ui, &mut s.highlight_output, "Highlight output (MobaXterm style)");
        hint(ui, "Colours what output means: failures red, warnings yellow, success green. Output a program colours itself is left alone.");
        ui.add_enabled_ui(s.highlight_output, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui_kit::checkbox(ui, &mut s.highlight.keywords, "Keywords (error, warning, ok)");
                ui_kit::checkbox(ui, &mut s.highlight.http, "HTTP methods and status codes");
                ui_kit::checkbox(ui, &mut s.highlight.addresses, "IP and MAC addresses");
                ui_kit::checkbox(ui, &mut s.highlight.links, "Links");
            });
        });
        ui.add_space(8.0);
        // Preview.
        let p = &self.draft.palette;
        egui::Frame::new()
            .fill(theme::rgb(p.background))
            .stroke(Stroke::new(1.0, theme::BORDER()))
            .inner_margin(8)
            .corner_radius(theme::RADIUS_CONTROL)
            .show(ui, |ui| {
                let font = egui::FontId::monospace(13.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new("user@host").font(font.clone()).color(theme::rgb(p.ansi[10])));
                    ui.label(RichText::new(":").font(font.clone()).color(theme::rgb(p.foreground)));
                    ui.label(RichText::new("~/projects").font(font.clone()).color(theme::rgb(p.ansi[12])));
                    ui.label(RichText::new("$ ls --color").font(font.clone()).color(theme::rgb(p.foreground)));
                });
                ui.horizontal(|ui| {
                    for color in &p.ansi[..16] {
                        ui.label(RichText::new("██").font(font.clone()).color(theme::rgb(*color)));
                    }
                });
                let rules = self.draft.highlight_rules();
                for line in PREVIEW_LINES {
                    preview_line(ui, line, p, rules, &font);
                }
            });
    }

    fn ssh(&mut self, ui: &mut Ui) {
        let s = &mut self.draft;
        egui::Grid::new("ssh").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("SSH browser");
            ui.vertical(|ui| {
                ui_kit::switch(ui, &mut s.ssh_auto_sftp, "Open the SFTP browser automatically for SSH sessions");
                ui_kit::switch(ui, &mut s.sftp_show_hidden, "Show hidden files (dot files)");
            });
            ui.end_row();

            ui.label("Remote monitoring");
            ui_kit::switch(ui, &mut s.ssh_remote_monitoring, "Show CPU / RAM / network / disk usage of the remote host");
            ui.end_row();

            ui.label("Authentication");
            ui.vertical(|ui| {
                ui_kit::switch(ui, &mut s.ssh_use_agent, format!("Use keys from {}", crate::backend::ssh::AGENT_NAME));
                ui_kit::switch(ui, &mut s.ssh_try_default_keys, "Try ~/.ssh/id_ed25519, id_ecdsa and id_rsa");
            });
            ui.end_row();

            ui.label("Save passwords");
            ui_kit::segmented(
                ui,
                "password-policy",
                &mut s.password_policy,
                &[
                    (PasswordPolicy::Ask, "Ask"),
                    (PasswordPolicy::Always, "Always"),
                    (PasswordPolicy::Never, "Never"),
                ],
            );
            ui.end_row();

            ui.label("Post-quantum SSH");
            ui.vertical(|ui| {
                ui_kit::segmented(ui, "ssh-protection", &mut s.ssh_protection, &[
                    (SshProtection::PreferHybrid, "Prefer hybrid"),
                    (SshProtection::RequireHybrid, "Require hybrid"),
                    (SshProtection::RequireComposite, "Hybrid + ML-DSA"),
                ]);
                hint(ui, match s.ssh_protection {
                    SshProtection::PreferHybrid => "Prefer hybrid key exchange. Allow classical fallback.",
                    SshProtection::RequireHybrid => "Require hybrid key exchange and 256-bit AEAD encryption.",
                    SshProtection::RequireComposite => "Also require an ML-DSA composite server key on every hop.",
                });
                hint(ui, "Applies to new SSH and SFTP connections, including jump hosts.");
            });
            ui.end_row();

            ui.label("Unknown host keys");
            ui.vertical(|ui| {
                ui_kit::radio_value(ui, &mut s.host_key_policy, HostKeyPolicy::AcceptNew, "Accept and remember automatically (like MobaXterm)");
                ui_kit::radio_value(ui, &mut s.host_key_policy, HostKeyPolicy::Ask, "Ask before trusting a new host");
                hint(ui, "Changed host keys always require confirmation.");
            });
            ui.end_row();

            ui.label("Keepalive");
            ui.horizontal(|ui| {
                ui.add(NumberInput::new(&mut s.ssh_keepalive_secs).range(0..=3600).suffix("s"));
                hint(ui, "0 = off");
            });
            ui.end_row();

            ui.label("Connect timeout");
            ui.add(NumberInput::new(&mut s.ssh_connect_timeout_secs).range(1..=600).suffix("s"));
            ui.end_row();

            ui.label("X11 display");
            ui.vertical(|ui| {
                let placeholder = if cfg!(windows) { "127.0.0.1:0.0" } else { "$DISPLAY" };
                ui_kit::input(ui, egui::TextEdit::singleline(&mut s.x11_display).desired_width(160.0).hint_text(placeholder));
                hint(ui, if cfg!(windows) {
                    "X11 forwarding sends windows to an X server running on this PC (e.g. VcXsrv, Xming)."
                } else if cfg!(target_os = "macos") {
                    "X11 forwarding sends windows to XQuartz. Leave empty to use $DISPLAY."
                } else {
                    "X11 forwarding sends windows to your X server (or XWayland). Leave empty to use $DISPLAY."
                });
            });
            ui.end_row();
        });
    }

    /// Reset everything this dialog edits, keeping state stored alongside the settings.
    fn restore_defaults(&mut self) {
        let old = std::mem::take(&mut self.draft);
        self.draft.recent_sessions = old.recent_sessions;
        self.draft.last_open_sessions = old.last_open_sessions;
        self.draft.show_sidebar = old.show_sidebar;
        self.draft.sidebar_width = old.sidebar_width;
        self.draft.mobaxterm_imported = true;
        self.font_error = None;
    }

    fn contents(&mut self, ui: &mut Ui, frame: modal::DialogFrame) -> Option<SettingsOutcome> {
        let mut outcome = None;
        let enter = !egui::Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let tabs = [
            (Tab::General, "General".to_owned()),
            (Tab::Appearance, "Appearance".to_owned()),
            (Tab::Terminal, "Terminal".to_owned()),
            (Tab::Keyboard, "Keyboard".to_owned()),
            (Tab::Colors, "Colors".to_owned()),
            (Tab::Ssh, "SSH".to_owned()),
        ];
        widgets::tab_strip(ui, &mut self.tab, &tabs);
        let height = widgets::tab_body_height(ui);
        widgets::tab_body(ui, height, |ui| match self.tab {
            Tab::General => self.general(ui),
            Tab::Appearance => self.appearance(ui),
            Tab::Terminal => self.terminal(ui),
            Tab::Keyboard => crate::dialogs::settings_keyboard::keyboard_page(ui, &mut self.draft),
            Tab::Colors => self.colors(ui),
            Tab::Ssh => self.ssh(ui),
        });
        let mut restored = false;
        widgets::footer(ui, |ui| {
            let cancel = widgets::cancel_button(ui);
            if cancel.clicked() {
                outcome = Some(SettingsOutcome::Cancel);
            }
            let ok = widgets::primary_button(ui, "OK");
            if frame.first {
                ok.request_focus();
            }
            let restore = ui
                .with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    widgets::secondary_button(ui, "Restore defaults")
                })
                .inner;
            if restore.clicked() {
                self.restore_defaults();
                restored = true;
            }
            let enter = enter && !frame.first && !cancel.has_focus() && !restore.has_focus();
            if (ok.clicked() || enter)
                && let Some(edited) = self.validated()
            {
                outcome = Some(SettingsOutcome::Apply {
                    original: Box::new(self.original.clone()),
                    edited: Box::new(edited),
                });
            }
        });
        if restored {
            self.preview(ui.ctx());
        }
        outcome
    }

    /// Show the settings dialog; returns what to do once it is closed. Escape or
    /// the close button cancel it (a click beside it doesn't); Enter applies it.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<SettingsOutcome> {
        let size = modal::Size::Fixed(DIALOG_SIZE);
        let shown = modal::show(ctx, "settings", "Settings", size, modal::Backdrop::Ignored, |ui, frame| {
            self.contents(ui, frame)
        });
        if shown.cancelled {
            return Some(SettingsOutcome::Cancel);
        }
        shown.inner
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::test_util::{input, key};

    fn show(ctx: &egui::Context, d: &mut SettingsDialog, events: Vec<egui::Event>) -> Option<SettingsOutcome> {
        let mut outcome = None;
        ctx.run_ui(input(events), |ui| outcome = d.show(ui.ctx()))
            .drop_without_applying_deltas();
        outcome
    }

    #[test]
    fn unusable_font_is_refused_and_current_one_kept() {
        let mut d = SettingsDialog::new(&Settings::default());
        let before = d.draft.font_name.clone();
        d.pick_font(r"C:\no\such\font.ttf".into());
        assert_eq!(d.draft.font_name, before);
        assert!(d.font_error.is_some());

        d.pick_font(fonts::BUILTIN_FONT.into());
        assert_eq!(d.draft.font_name, fonts::BUILTIN_FONT);
        assert!(d.font_error.is_none());
    }

    #[test]
    fn ok_refuses_a_newly_chosen_unusable_font() {
        let mut d = SettingsDialog::new(&Settings::default());
        d.draft.font_name = r"C:\no\such\font.ttf".into();
        assert!(d.validated().is_none());
        assert!(d.tab == Tab::Terminal && d.font_error.is_some());

        // A broken font that was already configured doesn't block other changes.
        let broken = Settings { font_name: r"C:\no\such\font.ttf".into(), ..Settings::default() };
        let mut d = SettingsDialog::new(&broken);
        assert!(d.font_error.is_some());
        d.draft.font_size += 1.0;
        assert!(d.validated().is_some());
    }

    #[test]
    fn restore_defaults_keeps_original_and_session_state() {
        let settings = Settings {
            font_size: 20.0,
            recent_sessions: vec!["abc".into()],
            last_open_sessions: vec!["def".into()],
            ..Settings::default()
        };
        let mut d = SettingsDialog::new(&settings);
        d.restore_defaults();
        assert_eq!(d.draft.font_size, Settings::default().font_size);
        assert_eq!(d.draft.recent_sessions, settings.recent_sessions);
        assert_eq!(d.draft.last_open_sessions, settings.last_open_sessions);
        assert_eq!(d.original.font_size, 20.0);
    }

    #[test]
    fn escape_cancels_unless_a_popup_is_open() {
        let ctx = egui::Context::default();
        let mut d = SettingsDialog::new(&Settings::default());
        assert!(show(&ctx, &mut d, vec![]).is_none());
        egui::Popup::open_id(&ctx, egui::Id::unique("some-popup"));
        assert!(show(&ctx, &mut d, vec![key(egui::Key::Escape)]).is_none());
        // egui forgets the (never shown) popup after one more frame.
        assert!(show(&ctx, &mut d, vec![]).is_none());
        assert!(matches!(show(&ctx, &mut d, vec![key(egui::Key::Escape)]), Some(SettingsOutcome::Cancel)));
    }

    #[test]
    fn terminal_schemes_offer_every_theme_and_classic_scheme_once() {
        let schemes = terminal_schemes();
        let names: Vec<&str> = schemes.iter().map(|p| p.name.as_str()).collect();
        for (i, name) in names.iter().enumerate() {
            assert!(!names[..i].contains(name), "{name} is listed twice");
        }
        for info in theme::themes() {
            let palette = theme::terminal_palette(&info.name).unwrap();
            assert!(names.contains(&palette.name.as_str()), "colours of theme {} missing", info.name);
        }
        for preset in Palette::presets() {
            assert!(names.contains(&preset.name.as_str()), "scheme {} missing", preset.name);
        }
    }

    #[test]
    fn colours_page_keeps_the_chosen_mode_while_nothing_is_edited() {
        let ctx = egui::Context::default();
        let monokai = Palette::presets().into_iter().find(|p| p.name == "Monokai").unwrap();
        let own = Settings { terminal_follows_theme: false, palette: monokai.clone(), ..Settings::default() };
        for settings in [Settings::default(), own] {
            let mut d = SettingsDialog::new(&settings);
            d.tab = Tab::Colors;
            for _ in 0..3 {
                assert!(show(&ctx, &mut d, vec![]).is_none());
            }
            assert_eq!(d.draft.terminal_follows_theme, settings.terminal_follows_theme);
            assert_eq!(d.draft.palette, settings.palette);
        }
    }

    #[test]
    fn every_page_renders() {
        let ctx = egui::Context::default();
        let mut d = SettingsDialog::new(&Settings::default());
        for tab in [Tab::General, Tab::Appearance, Tab::Terminal, Tab::Keyboard, Tab::Colors, Tab::Ssh] {
            d.tab = tab;
            assert!(show(&ctx, &mut d, vec![]).is_none());
        }
        assert!(!d.themes.is_empty() && !d.packs.is_empty());
    }
}
