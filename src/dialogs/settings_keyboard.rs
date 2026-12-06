//! Settings → Keyboard: shortcuts and the keys sent to the terminal.
//!
//! Every command lists its keys as key caps; "+" records a new one (the next key
//! press, Escape cancels), × removes one, "Reset" restores a command's defaults.
//! While recording, the app hands the raw key presses to [`capture`] before egui
//! sees them, so Tab, Enter, Escape or Ctrl+V never reach the dialog.

use egui::{
    pos2, vec2, Align, Color32, Context, CornerRadius, Event, FontId, Galley, Id, Key, Layout, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, TextEdit, Ui,
};
use std::sync::Arc;

use super::widgets;
use crate::config::{CtrlBackspace, Settings};
use crate::keybinds::{self, Chord, Command, Group, Keymap};
use crate::{motion, theme, ui_kit};

const LABEL_W: f32 = 200.0;
const CAP_H: f32 = 18.0;
const CAP_FONT: f32 = 10.5;

// ------------------------------------------------------------------ recorder

/// What the recorder caught.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Captured {
    Chord(Chord),
    Cancel,
}

#[derive(Clone, Copy, Default)]
struct Recorder {
    active: bool,
    /// The pass that last drew the recording page: recording ends by itself when
    /// the page is no longer shown (another Settings tab).
    frame: u64,
    captured: Option<Captured>,
}

fn recorder_id() -> Id {
    Id::unique("rustxterm-shortcut-recorder")
}

fn recorder(ctx: &Context) -> Recorder {
    ctx.data(|d| d.get_temp(recorder_id())).unwrap_or_default()
}

fn set_recorder(ctx: &Context, rec: Recorder) {
    ctx.data_mut(|d| d.insert_temp(recorder_id(), rec));
}

/// Take the first key press (and the text it typed) out of `events`.
pub fn capture_from(events: &mut Vec<Event>) -> Option<Captured> {
    let index = events
        .iter()
        .position(|e| matches!(e, Event::Key { pressed: true, key, .. } if !keybinds::is_modifier_key(*key)))?;
    let Event::Key { key, modifiers, .. } = events.remove(index) else {
        return None;
    };
    if matches!(events.get(index), Some(Event::Text(_))) {
        events.remove(index);
    }
    Some(if key == Key::Escape && !modifiers.any() { Captured::Cancel } else { Captured::Chord(Chord::from_event(key, modifiers)) })
}

/// The app's raw-input hook: while a shortcut is being recorded, the next key
/// press is taken out of the frame's input. Returns whether recording is on (the
/// input must then reach egui unchanged otherwise).
pub fn capture(ctx: &Context, events: &mut Vec<Event>) -> bool {
    let mut rec = recorder(ctx);
    if !rec.active || ctx.cumulative_frame_nr() > rec.frame + 1 {
        return false;
    }
    if rec.captured.is_none() {
        rec.captured = capture_from(events);
        if rec.captured.is_some() {
            set_recorder(ctx, rec);
            ctx.request_repaint();
        }
    }
    true
}

/// The Settings dialog is closed: stop recording and forget the page's notice.
pub fn stop_recording(ctx: &Context) {
    if recorder(ctx).active {
        set_recorder(ctx, Recorder::default());
    }
    ctx.data_mut(|d| {
        let st: &mut PageState = d.get_temp_mut_or_default(state_id());
        st.recording = None;
        st.notice = None;
    });
}

// ------------------------------------------------------------------ key caps

fn cap_galleys(ui: &Ui, parts: &[&str], color: Color32) -> Vec<Arc<Galley>> {
    parts
        .iter()
        .map(|p| ui.painter().layout_no_wrap((*p).to_owned(), FontId::proportional(CAP_FONT), color))
        .collect()
}

fn caps_width(galleys: &[Arc<Galley>]) -> f32 {
    galleys.iter().map(|g| (g.size().x + 10.0).max(CAP_H)).sum::<f32>() + 3.0 * galleys.len().saturating_sub(1) as f32
}

/// Paint key caps left to right from `left`, centred on `cy`.
fn paint_caps(ui: &Ui, left: f32, cy: f32, galleys: Vec<Arc<Galley>>, border: Color32, text: Color32) {
    let painter = ui.painter();
    let mut x = left;
    for g in galleys {
        let w = (g.size().x + 10.0).max(CAP_H);
        let cap = Rect::from_min_size(pos2(x, cy - CAP_H / 2.0), vec2(w, CAP_H));
        painter.rect(cap, 4.0, theme::INPUT_BG(), Stroke::new(1.0, border), StrokeKind::Inside);
        painter.galley(cap.center() - g.size() / 2.0, g, text);
        x += w + 3.0;
    }
}

fn caps(ui: &mut Ui, parts: &[&str]) -> Response {
    let galleys = cap_galleys(ui, parts, theme::TEXT_DIM());
    let (rect, response) = ui.allocate_exact_size(vec2(caps_width(&galleys), CAP_H + 2.0), Sense::hover());
    paint_caps(ui, rect.left(), rect.center().y, galleys, theme::BORDER(), theme::TEXT_DIM());
    response
}

/// A chord as small key caps (Ctrl, Shift, C).
pub fn chord_caps(ui: &mut Ui, chord: &Chord) -> Response {
    caps(ui, &chord.parts())
}

/// Key caps for a written shortcut such as "Ctrl+Left / Ctrl+Right" or "Alt+drag"
/// (words after the last "+" that aren't keys stay plain text).
pub fn text_caps(ui: &mut Ui, text: &str) {
    for (i, alternative) in text.split(" / ").enumerate() {
        if i > 0 {
            ui.label(RichText::new("/").small().color(theme::TEXT_MUTED()));
        }
        match Chord::parse(alternative) {
            Ok(chord) => {
                chord_caps(ui, &chord);
            }
            Err(_) => {
                let parts: Vec<&str> = alternative.split('+').collect();
                caps(ui, &parts);
            }
        }
    }
}

// ---------------------------------------------------------------------- page

#[derive(Clone, Default)]
struct PageState {
    filter: String,
    /// The command a key is being recorded for.
    recording: Option<Command>,
    /// Result of the last action (import, refused key): (text, is a warning).
    notice: Option<(String, bool)>,
}

fn state_id() -> Id {
    Id::unique("settings-keyboard-page")
}

/// Add a recorded `chord` to `cmd`; returns a notice for the user, if any.
fn add_recorded(settings: &mut Settings, cmd: Command, chord: Chord) -> Option<(String, bool)> {
    if let Err(why) = chord.bindable() {
        return Some((format!("{chord} can't be a shortcut. {why}."), true));
    }
    let mut chords = keybinds::effective(&settings.keybindings, cmd);
    if !chords.contains(&chord) {
        chords.push(chord);
    }
    keybinds::set_chords(&mut settings.keybindings, cmd, &chords);
    None
}

/// Import the `[HotKeys]` of MobaXterm.ini (the one MobaXterm uses, or a picked file).
fn import_moba(settings: &mut Settings) -> Option<(String, bool)> {
    let path = crate::mobaimport::candidate_ini_paths().into_iter().next().or_else(|| {
        rfd::FileDialog::new()
            .set_title("Select MobaXterm.ini")
            .add_filter("MobaXterm configuration", &["ini"])
            .pick_file()
    })?;
    let hotkeys = match crate::mobaimport::hotkeys_from_file(&path) {
        Ok(h) => h,
        Err(e) => return Some((format!("Can't read {}: {e}", path.display()), true)),
    };
    if hotkeys.hotkeys.is_empty() {
        return Some((
            format!("{} uses MobaXterm's default hotkeys, which are already RustXterm's defaults.", path.display()),
            false,
        ));
    }
    let report = keybinds::import_moba_hotkeys(&mut settings.keybindings, &hotkeys.hotkeys, hotkeys.shift_insert_pastes);
    let applied: Vec<String> = report
        .applied
        .iter()
        .map(|(name, keys, cmd)| {
            let keys = if keys.is_empty() { "none".to_owned() } else { keys.clone() };
            format!("{name} → {} ({keys})", cmd.label())
        })
        .collect();
    let mut text = format!("Imported from {}: {}.", path.display(), if applied.is_empty() { "nothing".to_owned() } else { applied.join(", ") });
    if !report.skipped.is_empty() {
        text.push_str(&format!(" Not available in RustXterm: {}.", report.skipped.join(", ")));
    }
    Some((text, false))
}

fn matches_filter(cmd: Command, keymap: &Keymap, filter: &str) -> bool {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return true;
    }
    let info = cmd.info();
    let keys = keymap.chords(cmd).iter().map(|c| c.to_string().to_lowercase()).collect::<Vec<_>>().join(" ");
    filter.split_whitespace().all(|word| {
        info.label.to_lowercase().contains(word)
            || info.group.label().to_lowercase().contains(word)
            || info.id.contains(word)
            || keys.contains(word)
    })
}

/// The "Keyboard" page of the Settings dialog.
pub fn keyboard_page(ui: &mut Ui, settings: &mut Settings) {
    let ctx = ui.ctx().clone();
    let mut st: PageState = ctx.data(|d| d.get_temp(state_id())).unwrap_or_default();

    // A key recorded since the last frame. Recording that was left (another tab
    // was shown meanwhile) is dropped.
    let rec = recorder(&ctx);
    if st.recording.is_some() && rec.active && ctx.cumulative_frame_nr() > rec.frame + 1 {
        st.recording = None;
    }
    if let (Some(cmd), Some(captured)) = (st.recording, rec.captured) {
        st.recording = None;
        st.notice = match captured {
            Captured::Cancel => None,
            Captured::Chord(chord) => add_recorded(settings, cmd, chord),
        };
    }
    set_recorder(&ctx, Recorder { active: st.recording.is_some(), frame: ctx.cumulative_frame_nr(), captured: None });

    // Search, import, reset all.
    ui.horizontal(|ui| {
        ui_kit::input(ui, TextEdit::singleline(&mut st.filter).hint_text("Search shortcuts…").desired_width(220.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let reset = ui.add_enabled_ui(!settings.keybindings.is_empty(), |ui| widgets::secondary_button(ui, "Reset all"));
            if reset.inner.on_hover_text("Every shortcut back to its default").clicked() {
                settings.keybindings.clear();
                st.recording = None;
                st.notice = Some(("All shortcuts are back to their defaults.".into(), false));
            }
            if widgets::secondary_button(ui, "Import from MobaXterm")
                .on_hover_text("Read the [HotKeys] you changed in MobaXterm.ini")
                .clicked()
            {
                st.recording = None;
                st.notice = import_moba(settings);
            }
        });
    });
    if let Some((text, warning)) = &st.notice {
        ui.add_space(2.0);
        let color = if *warning { theme::WARN() } else { theme::TEXT_DIM() };
        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
    }
    ui.add_space(6.0);

    let keymap = Keymap::new(&settings.keybindings);
    let conflicts = keymap.conflicts();
    if !conflicts.is_empty() {
        let keys: Vec<String> = conflicts.iter().map(|(c, _)| c.to_string()).collect();
        let text = format!("Bound to more than one command: {}. The first command listed takes the key.", keys.join(", "));
        ui.add(egui::Label::new(RichText::new(text).color(theme::WARN())).wrap());
        ui.add_space(6.0);
    }
    let mut any = false;
    for group in Group::ALL {
        let commands: Vec<Command> = Command::ALL
            .into_iter()
            .filter(|c| c.info().group == group && matches_filter(*c, &keymap, &st.filter))
            .collect();
        if commands.is_empty() {
            continue;
        }
        any = true;
        widgets::section_title(ui, group.label());
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for cmd in commands {
                command_row(ui, settings, &keymap, cmd, &mut st);
            }
        });
        ui.add_space(8.0);
    }
    if !any {
        ui.label(RichText::new(format!("No shortcut matches \"{}\".", st.filter.trim())).color(theme::TEXT_MUTED()));
    }

    widgets::hairline(ui);
    terminal_keys(ui, settings);

    ctx.data_mut(|d| d.insert_temp(state_id(), st));
}

/// One command: its label, key caps (× removes one), "+" (records a new key)
/// and "Reset" when it differs from the defaults; conflicts are flagged below.
fn command_row(ui: &mut Ui, settings: &mut Settings, keymap: &Keymap, cmd: Command, st: &mut PageState) {
    let chords = keymap.chords(cmd).to_vec();
    let recording = st.recording == Some(cmd);
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.allocate_ui_with_layout(vec2(LABEL_W, theme::ROW_H), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(LABEL_W);
            ui.label(RichText::new(cmd.label()).color(theme::TEXT()));
        });
        for (i, chord) in chords.iter().enumerate() {
            let conflict = keymap.commands_for(chord).len() > 1;
            if chord_pill(ui, Id::unique(("shortcut-pill", cmd.id(), i)), chord, conflict).clicked() {
                remove = Some(*chord);
            }
        }
        if recording {
            recording_pill(ui);
        } else if ghost_text_button(ui, Id::unique(("shortcut-add", cmd.id())), "+", true)
            .on_hover_text("Add a shortcut: press the keys (Esc cancels)")
            .clicked()
        {
            st.recording = Some(cmd);
            st.notice = None;
        }
        if keybinds::is_customized(&settings.keybindings, cmd)
            && ghost_text_button(ui, Id::unique(("shortcut-reset", cmd.id())), "Reset", false)
                .on_hover_text(defaults_hint(cmd))
                .clicked()
        {
            settings.keybindings.remove(cmd.id());
        }
    });
    if let Some(chord) = remove {
        let rest: Vec<Chord> = chords.iter().copied().filter(|c| *c != chord).collect();
        keybinds::set_chords(&mut settings.keybindings, cmd, &rest);
    }
    // Conflicts and AltGr clashes, under the row.
    for chord in &chords {
        let others: Vec<&str> = keymap.commands_for(chord).into_iter().filter(|c| *c != cmd).map(Command::label).collect();
        if !others.is_empty() {
            let winner = keymap.lookup(chord) == Some(cmd);
            let text = if winner {
                format!("{chord} is also bound to {}; it runs this command.", others.join(", "))
            } else {
                format!("{chord} is also bound to {}, which takes it.", others.join(", "))
            };
            note(ui, &text, theme::WARN());
        }
        if chord.ctrl && chord.alt
            && let Some(text) = crate::keylayout::altgr_text(chord.key, None, chord.shift).filter(|t| !t.is_empty())
        {
            note(ui, &format!("{chord} types \"{text}\" on your keyboard layout (AltGr), so it is never a shortcut."), theme::TEXT_MUTED());
        }
    }
}

fn defaults_hint(cmd: Command) -> String {
    let defaults: Vec<String> = keybinds::defaults(cmd).iter().map(Chord::to_string).collect();
    if defaults.is_empty() { "Reset to the default: none".into() } else { format!("Reset to the default: {}", defaults.join(", ")) }
}

fn note(ui: &mut Ui, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 4.0);
        ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
    });
}

/// A recorded chord: key caps with a × that appears on hover. Returns the ×'s response.
fn chord_pill(ui: &mut Ui, id: Id, chord: &Chord, conflict: bool) -> Response {
    let galleys = cap_galleys(ui, &chord.parts(), theme::TEXT_DIM());
    let size = vec2(4.0 + caps_width(&galleys) + 2.0 + 14.0, theme::ROW_H);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let pill = ui.interact(rect, id, Sense::hover());
    let x_rect = Rect::from_center_size(pos2(rect.right() - 8.0, rect.center().y), vec2(12.0, 12.0));
    let close = ui.interact(x_rect, id.with("remove"), Sense::click()).on_hover_text("Remove this shortcut");
    let hovered = pill.hovered() || close.hovered();
    let ctx = ui.ctx().clone();
    let fill = motion::fade_color(&ctx, id.with("fill"), hovered, Color32::TRANSPARENT, theme::BG_HOVER());
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_CONTROL), fill);
    }
    let border = if conflict { theme::WARN() } else { theme::BORDER() };
    let text = if conflict { theme::WARN() } else { theme::TEXT_DIM() };
    paint_caps(ui, rect.left() + 4.0, rect.center().y, galleys, border, text);
    let shown = motion::toggle(&ctx, id.with("x"), hovered, motion::FAST);
    if shown > 0.0 {
        let color = motion::fade_color(&ctx, id.with("x-color"), close.hovered(), theme::TEXT_MUTED(), theme::BAD()).gamma_multiply(shown);
        let c = x_rect.center();
        let s = 3.0;
        let stroke = Stroke::new(1.5, color);
        ui.painter().line_segment([c + vec2(-s, -s), c + vec2(s, s)], stroke);
        ui.painter().line_segment([c + vec2(-s, s), c + vec2(s, -s)], stroke);
    }
    close
}

/// "Press keys…" in an accent outline while recording.
fn recording_pill(ui: &mut Ui) {
    let galley = ui.painter().layout_no_wrap("Press keys…  Esc cancels".to_owned(), FontId::proportional(theme::FONT_SMALL), theme::ACCENT());
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, CAP_H + 2.0), Sense::hover());
    let rect = Rect::from_center_size(rect.center(), vec2(rect.width(), CAP_H + 2.0));
    ui.painter().rect(rect, CornerRadius::same(theme::RADIUS_CONTROL), theme::ACCENT().gamma_multiply(0.12), Stroke::new(1.0, theme::ACCENT()), StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, theme::ACCENT());
}

/// A small borderless text button: muted, brighter (accent if `accent`) on hover.
fn ghost_text_button(ui: &mut Ui, id: Id, text: &str, accent: bool) -> Response {
    let font = FontId::proportional(if text.len() == 1 { 15.0 } else { theme::FONT_SMALL });
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, theme::TEXT_MUTED());
    let w = (galley.size().x + 12.0).max(theme::ROW_H);
    let (rect, _) = ui.allocate_exact_size(vec2(w, theme::ROW_H), Sense::hover());
    let response = ui.interact(rect, id, Sense::click());
    let ctx = ui.ctx().clone();
    let hovered = response.hovered() || response.has_focus();
    let fill = motion::fade_color(&ctx, id.with("fill"), hovered, Color32::TRANSPARENT, theme::BG_HOVER());
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_CONTROL), fill);
    }
    let hot = if accent { theme::ACCENT() } else { theme::TEXT() };
    let color = motion::fade_color(&ctx, id.with("text"), hovered, theme::TEXT_MUTED(), hot);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

/// Clipboard and editing keys inside terminals.
fn terminal_keys(ui: &mut Ui, settings: &mut Settings) {
    widgets::section_title(ui, "Terminal keys");
    ui.add_space(2.0);
    egui::Grid::new("terminal-keys").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Clipboard");
        ui.vertical(|ui| {
            ui_kit::switch(ui, &mut settings.ctrl_c_copies_selection, "Ctrl+C copies the selection (otherwise it sends ^C)");
            ui_kit::switch(ui, &mut settings.ctrl_v_pastes, "Ctrl+V pastes (otherwise it sends ^V)");
        });
        ui.end_row();

        ui.label("Ctrl+Backspace");
        ui.vertical(|ui| {
            let options = [
                (CtrlBackspace::Auto, "Automatic: ^W, or ^H in Windows shells"),
                (CtrlBackspace::CtrlW, "^W (bash, zsh, vim)"),
                (CtrlBackspace::CtrlH, "^H (PowerShell, cmd)"),
                (CtrlBackspace::EscDel, "ESC DEL (readline Alt+Backspace)"),
                (CtrlBackspace::Backspace, "Same as Backspace"),
            ];
            let selected = options.iter().find(|(v, _)| *v == settings.ctrl_backspace).map_or("", |(_, l)| *l);
            ui_kit::ComboBox::from_id_salt("ctrl-backspace").selected_text(selected).width(280.0).show_ui(ui, |ui| {
                for (value, label) in options {
                    ui_kit::combo_value(ui, &mut settings.ctrl_backspace, value, label);
                }
            });
            ui.label(
                RichText::new("Deletes the previous word. Ctrl+Delete and Ctrl+←/→ send the standard xterm keys, which PSReadLine, bash and vim understand.")
                    .small()
                    .color(theme::TEXT_MUTED()),
            );
        });
        ui.end_row();

        ui.label(keybinds::ALT_NAME);
        ui.vertical(|ui| {
            let meta = if keybinds::MAC {
                "Option is Meta (Option+key sends ESC + key, e.g. Option+B: word back)"
            } else {
                "Alt is Meta (Alt+key sends ESC + key, e.g. Alt+B: word back)"
            };
            ui_kit::switch(ui, &mut settings.alt_is_meta, meta);
            let note = if keybinds::MAC {
                "Otherwise Option types the layout's characters (å, @, €). Option keys that type text are never shortcuts."
            } else {
                "AltGr always types its character: on layouts with AltGr (German, French…) a Ctrl+Alt shortcut that would type a character is left to the text."
            };
            ui.label(RichText::new(note).small().color(theme::TEXT_MUTED()));
        });
        ui.end_row();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::test_util::input;
    use egui::Modifiers;

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn recorder_takes_the_first_real_key() {
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let mut events = vec![press(Key::ControlLeft, Modifiers::CTRL), press(Key::K, ctrl_shift), Event::Text("x".into())];
        assert_eq!(capture_from(&mut events), Some(Captured::Chord(Chord::new(true, false, true, Key::K))));
        assert_eq!(events, vec![press(Key::ControlLeft, Modifiers::CTRL)]);
        let mut events = vec![press(Key::Escape, Modifiers::NONE)];
        assert_eq!(capture_from(&mut events), Some(Captured::Cancel));
        assert!(events.is_empty(), "Escape must not reach the dialog");
        let mut events = vec![press(Key::Escape, Modifiers::SHIFT)];
        assert_eq!(capture_from(&mut events), Some(Captured::Chord(Chord::new(false, false, true, Key::Escape))));
        assert_eq!(capture_from(&mut vec![Event::Text("a".into())]), None);
    }

    fn page(ctx: &Context, settings: &mut Settings, events: Vec<Event>) {
        ctx.run_ui(input(events), |ui| keyboard_page(ui, settings)).drop_without_applying_deltas();
    }

    #[test]
    fn recording_adds_a_shortcut_and_refuses_text_keys() {
        let ctx = Context::default();
        let mut settings = Settings::default();
        page(&ctx, &mut settings, vec![]);
        // Start recording for "Find" (as the + button does).
        ctx.data_mut(|d| {
            let st: &mut PageState = d.get_temp_mut_or_default(state_id());
            st.recording = Some(Command::Find);
        });
        page(&ctx, &mut settings, vec![]);
        assert!(recorder(&ctx).active);
        // The raw-input hook catches Ctrl+Alt+F.
        let mut raw = vec![press(Key::F, Modifiers::CTRL | Modifiers::ALT)];
        assert!(capture(&ctx, &mut raw));
        assert!(raw.is_empty());
        page(&ctx, &mut settings, raw);
        assert!(!recorder(&ctx).active);
        // The recorded key is added after Find's defaults (Cmd shortcuts first on macOS).
        let expected: &[&str] = if crate::keybinds::MAC {
            &["Cmd+F", "Cmd+Shift+F", "Ctrl+Option+F"]
        } else {
            &["Ctrl+Shift+F", "Ctrl+Alt+F"]
        };
        assert_eq!(settings.keybindings.get("find").cloned(), Some(expected.iter().map(|s| s.to_string()).collect()));
        // A plain letter is refused with a notice.
        ctx.data_mut(|d| d.get_temp_mut_or_default::<PageState>(state_id()).recording = Some(Command::Copy));
        page(&ctx, &mut settings, vec![]);
        let mut raw = vec![press(Key::Q, Modifiers::NONE), Event::Text("q".into())];
        assert!(capture(&ctx, &mut raw));
        page(&ctx, &mut settings, raw);
        assert!(!settings.keybindings.contains_key("copy"));
        let notice = ctx.data(|d| d.get_temp::<PageState>(state_id())).and_then(|s| s.notice);
        assert!(notice.is_some_and(|(_, warning)| warning));
        // Not recording: the hook leaves the input alone.
        let mut raw = vec![press(Key::Q, Modifiers::CTRL)];
        assert!(!capture(&ctx, &mut raw));
        assert_eq!(raw.len(), 1);
        // Recording ends when the page is no longer shown (another Settings tab).
        ctx.data_mut(|d| d.get_temp_mut_or_default::<PageState>(state_id()).recording = Some(Command::Copy));
        page(&ctx, &mut settings, vec![]);
        ctx.run_ui(input(vec![]), |_| {}).drop_without_applying_deltas();
        let mut raw = vec![press(Key::Q, Modifiers::CTRL)];
        assert!(!capture(&ctx, &mut raw), "keys typed elsewhere must not be recorded");
        page(&ctx, &mut settings, vec![]);
        assert_eq!(ctx.data(|d| d.get_temp::<PageState>(state_id())).and_then(|s| s.recording), None);
    }

    #[test]
    fn filter_matches_labels_groups_and_keys() {
        let keymap = Keymap::new(&Default::default());
        assert!(matches_filter(Command::Paste, &keymap, "paste"));
        assert!(matches_filter(Command::Paste, &keymap, "shift+insert"));
        assert!(matches_filter(Command::Paste, &keymap, "clipboard"));
        assert!(!matches_filter(Command::Paste, &keymap, "zoom"));
        assert!(matches_filter(Command::ZoomIn, &keymap, "font"));
    }
}
