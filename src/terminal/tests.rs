//! Headless tests of the terminal pipeline: backend bytes -> emulator ->
//! listener replies, and synthetic egui input -> terminal widget -> bytes.

use egui::{pos2, vec2, Event, Id, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use super::view::{self, EndedKey, ViewOutput, ViewParams, ViewState};
use super::{BackendCmd, Terminal};
use crate::clipboard::Clipboard;
use crate::config::Settings;

fn setup() -> (egui::Context, Terminal, UnboundedReceiver<BackendCmd>) {
    let ctx = egui::Context::default();
    crate::fonts::install_fonts(&ctx, &Settings::default().font_name);
    let term = Terminal::new(&ctx, &Settings::default());
    let (tx, rx) = unbounded_channel();
    term.set_backend(Some(tx));
    (ctx, term, rx)
}

fn drain(rx: &mut UnboundedReceiver<BackendCmd>) -> Vec<BackendCmd> {
    let mut out = Vec::new();
    while let Ok(cmd) = rx.try_recv() {
        out.push(cmd);
    }
    out
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn button(pos: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    }
}

fn wheel_lines(lines: f32) -> Event {
    Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, lines),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    }
}

/// Input for one frame of an 800x600 focused window.
fn input(events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
        focused: true,
        events,
        ..Default::default()
    }
}

fn frame(
    ctx: &egui::Context,
    term: &mut Terminal,
    state: &mut ViewState,
    settings: &Settings,
    ended: bool,
    events: Vec<Event>,
) -> ViewOutput {
    frame_mods(ctx, term, state, settings, ended, Modifiers::NONE, events)
}

/// One frame with `mods` as the held modifier keys.
fn frame_mods(
    ctx: &egui::Context,
    term: &mut Terminal,
    state: &mut ViewState,
    settings: &Settings,
    ended: bool,
    mods: Modifiers,
    events: Vec<Event>,
) -> ViewOutput {
    let mut all = vec![Event::ModifiersChanged(mods)];
    all.extend(events);
    frame_raw(ctx, term, state, settings, ended, input(all))
}

fn frame_raw(
    ctx: &egui::Context,
    term: &mut Terminal,
    state: &mut ViewState,
    settings: &Settings,
    ended: bool,
    raw: RawInput,
) -> ViewOutput {
    let mut result = None;
    let mut clipboard = Clipboard::new();
    let params = ViewParams {
        settings,
        font_size: 14.0,
        font_generation: 1,
        ended,
        border: None,
    };
    ctx.run_ui(raw, |ui| {
        result = Some(view::show(ui, Id::unique("test-term"), term, state, &params, &mut clipboard));
    })
    .drop_without_applying_deltas();
    result.unwrap()
}

#[test]
fn emulator_listener_roundtrip() {
    let (_ctx, mut term, mut rx) = setup();
    let feeder = term.feeder();
    feeder.feed(b"hello\r\nworld\x1b]0;My Title\x07");
    assert_eq!(term.buffer_text(), "hello\r\nworld");
    assert_eq!(term.take_title().as_deref(), Some("My Title"));

    // Device status report must be answered through the backend channel.
    feeder.feed(b"\x1b[6n");
    let replies = drain(&mut rx);
    assert!(
        matches!(replies.as_slice(), [BackendCmd::Input(b)] if b == b"\x1b[2;6R"),
        "unexpected replies {replies:?}"
    );

    // Bracketed paste is honoured once the application enables it.
    assert_eq!(term.paste_bytes("a\nb"), b"a\rb");
    feeder.feed(b"\x1b[?2004h");
    assert_eq!(term.paste_bytes("a\nb"), b"\x1b[200~a\rb\x1b[201~");

    // Resizing notifies the backend once.
    assert!(term.resize(100, 30, 8.0, 16.0));
    assert!(!term.resize(100, 30, 8.0, 16.0));
    let replies = drain(&mut rx);
    assert!(matches!(replies.as_slice(), [BackendCmd::Resize { cols: 100, rows: 30, .. }]));

    // After a restart the old backend's feeder is ignored.
    term.new_gate();
    feeder.feed(b"STALE");
    assert!(!term.buffer_text().contains("STALE"));
    term.feeder().feed(b"\r\nfresh");
    assert!(term.buffer_text().ends_with("fresh"));

    // Select all + selection text, clear scrollback, reset.
    term.select_all();
    assert!(term.selection_text().unwrap().contains("hello"));
    for i in 0..200 {
        term.feeder().feed(format!("line {i}\r\n").as_bytes());
    }
    assert!(term.buffer_text().contains("line 0"));
    term.clear_scrollback();
    assert!(!term.buffer_text().contains("line 0"));
    term.reset();
    assert_eq!(term.buffer_text(), "");
}

#[test]
fn widget_translates_keyboard_input() {
    let (ctx, mut term, _rx) = setup();
    let settings = Settings::default();
    let mut state = ViewState::default();
    // First frame takes focus and sizes the grid to the 800x600 window.
    // egui applies the focus-lock filter (keeps Tab/Esc/arrows) from the second focused frame.
    frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    assert!(frame(&ctx, &mut term, &mut state, &settings, false, vec![]).has_focus);
    assert!(term.size.cols > 40 && term.size.rows > 20, "grid {:?}", term.size);

    let out = frame(
        &ctx,
        &mut term,
        &mut state,
        &settings,
        false,
        vec![
            Event::Text("ls -la".into()),
            key(Key::Enter, Modifiers::NONE),
            Event::Copy, // Ctrl+C
            key(Key::ArrowUp, Modifiers::NONE),
            key(Key::Tab, Modifiers::NONE),
            key(Key::D, Modifiers::CTRL),
            key(Key::Backspace, Modifiers::NONE),
            key(Key::Escape, Modifiers::NONE),
        ],
    );
    assert_eq!(out.input, b"ls -la\r\x03\x1b[A\t\x04\x7f\x1b".to_vec());
    assert!(out.paste.is_none());

    // Pastes are handed to the app (which applies bracketed paste / confirmation).
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::Paste("echo hi\n".into())]);
    assert_eq!(out.paste.as_deref(), Some("echo hi\n"));
    assert!(out.input.is_empty());

    // Application cursor mode switches arrow encoding.
    term.feeder().feed(b"\x1b[?1h");
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    assert_eq!(out.input, b"\x1bOD".to_vec());
}

#[test]
fn ended_session_keys() {
    let (ctx, mut term, _rx) = setup();
    let settings = Settings::default();
    let mut state = ViewState::default();
    frame(&ctx, &mut term, &mut state, &settings, true, vec![]);
    let out = frame(&ctx, &mut term, &mut state, &settings, true, vec![Event::Text("r".into())]);
    assert_eq!(out.ended_key, Some(EndedKey::Restart));
    assert!(out.input.is_empty());
    let out = frame(&ctx, &mut term, &mut state, &settings, true, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(out.ended_key, Some(EndedKey::Close));
    let out = frame(&ctx, &mut term, &mut state, &settings, true, vec![Event::Text("S".into())]);
    assert_eq!(out.ended_key, Some(EndedKey::Save));
}

#[test]
fn renders_complex_content_without_panicking() {
    let (ctx, mut term, _rx) = setup();
    let settings = Settings::default();
    let mut state = ViewState::default();
    frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    let feeder = term.feeder();
    // Colors, attributes, wide chars, combining marks, box drawing, powerline, alt screen.
    feeder.feed("\x1b[1;31mbold red\x1b[0m \x1b[4munder\x1b[0m \x1b[7minv\x1b[0m \x1b[38;5;196m256\x1b[38;2;10;200;30mrgb\x1b[0m\r\n".as_bytes());
    feeder.feed("你好世界 e\u{301} 🦀 ┌─┬─┐ ╔═╗ █▓▒░ \u{E0B0}\r\n".as_bytes());
    feeder.feed("│ │ │ ║ ║\r\n└─┴─┘ ╚═╝\r\n".as_bytes());
    for i in 0..300 {
        feeder.feed(format!("{i:>4} {}\r\n", "x".repeat(i % 120)).as_bytes());
    }
    frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    // Scroll back into history with the wheel and render again.
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 5.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    };
    frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(pos2(300.0, 300.0)), wheel]);
    // Smooth scrolling eases there over a few frames.
    for _ in 0..12 {
        frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    }
    assert!(term.core.lock().term.grid().display_offset() > 0);
    feeder.feed(b"\x1b[?1049h\x1b[2J\x1b[Halt screen\x1b[?1049l");
    frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    // Tiny window must not panic either.
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(3.0, 3.0))),
        ..Default::default()
    };
    let mut clipboard = Clipboard::new();
    let params = ViewParams {
        settings: &settings,
        font_size: 14.0,
        font_generation: 1,
        ended: false,
        border: None,
    };
    ctx.run_ui(raw, |ui| {
        view::show(ui, Id::unique("tiny"), &mut term, &mut state, &params, &mut clipboard);
    })
    .drop_without_applying_deltas();
}

/// A focused widget with the focus-lock filter active (it applies from the second frame).
fn focused(settings: &Settings) -> (egui::Context, Terminal, ViewState, UnboundedReceiver<BackendCmd>) {
    let (ctx, mut term, rx) = setup();
    let mut state = ViewState::default();
    frame(&ctx, &mut term, &mut state, settings, false, vec![]);
    assert!(frame(&ctx, &mut term, &mut state, settings, false, vec![]).has_focus);
    (ctx, term, state, rx)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn copy_and_cut_events() {
    // Copying with Ctrl+C is on by default except on macOS (where Cmd+C copies).
    let settings = Settings { copy_on_select: false, ctrl_c_copies_selection: true, ..Settings::default() };
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    term.feeder().feed(b"hello world");

    // Ctrl+C / Ctrl+Insert (both arrive as Event::Copy) copy an existing selection.
    term.select_all();
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::Copy]);
    assert!(out.input.is_empty(), "sent {:?}", out.input);
    assert!(term.selection_text().is_none(), "selection is cleared after copying");
    // Without a selection they interrupt.
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::Copy]);
    assert_eq!(out.input, vec![0x03]);

    // Shift+Delete (with any other modifiers) arrives as Event::Cut.
    let shift = Modifiers::SHIFT;
    let out = frame_mods(&ctx, &mut term, &mut state, &settings, false, shift, vec![Event::Cut]);
    assert_eq!(out.input, b"\x1b[3;2~");
    let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
    let out = frame_mods(&ctx, &mut term, &mut state, &settings, false, ctrl_shift, vec![Event::Cut]);
    assert_eq!(out.input, b"\x1b[3;6~");
    // Ctrl+X.
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::Cut]);
    assert_eq!(out.input, vec![0x18]);

    // Ctrl+C still copies after the session ended.
    term.feeder().feed(b"\r\nsecond line");
    term.select_all();
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    let out = frame(&ctx, &mut term, &mut state, &settings, true, vec![key(Key::C, ctrl)]);
    assert!(out.input.is_empty() && out.ended_key.is_none());
    if let Some(clip) = Clipboard::new().get() {
        assert!(clip.contains("second line"), "clipboard {clip:?}");
    }
    // Copy with a selection works after the end too; without one nothing is sent.
    term.select_all();
    let out = frame(&ctx, &mut term, &mut state, &settings, true, vec![Event::Copy, Event::Copy]);
    assert!(out.input.is_empty());
}

#[test]
fn ctrl_c_and_ctrl_v_follow_the_settings() {
    // Keys arrive as key presses (the app turns off egui's clipboard translation).
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    let settings = Settings { copy_on_select: false, ctrl_c_copies_selection: false, ctrl_v_pastes: false, ..Settings::default() };
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    term.feeder().feed(b"hello");
    term.select_all();
    // Off: ^C even with a selection (which stays), ^V instead of pasting.
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![key(Key::C, ctrl), key(Key::V, ctrl)]);
    assert_eq!(out.input, vec![0x03, 0x16]);
    assert!(out.paste.is_none());
    assert!(term.selection_text().is_some());
    // On: without a selection Ctrl+C interrupts. (Ctrl+V would read the system
    // clipboard, which other tests write concurrently: not exercised here.)
    let on = Settings { ctrl_c_copies_selection: true, ctrl_v_pastes: true, ..settings.clone() };
    term.clear_selection();
    let out = frame(&ctx, &mut term, &mut state, &on, false, vec![key(Key::C, ctrl)]);
    assert_eq!(out.input, vec![0x03]);
    // Ctrl+Shift+C/V are app shortcuts now: the view sends their control codes only
    // when they are unbound (the app takes bound keys out of the input first).
    let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
    let out = frame(&ctx, &mut term, &mut state, &on, false, vec![key(Key::C, ctrl_shift)]);
    assert_eq!(out.input, vec![0x03]);
    // Ctrl+Insert / Shift+Insert when unbound: their xterm sequences.
    let out = frame(&ctx, &mut term, &mut state, &on, false, vec![key(Key::Insert, ctrl), key(Key::Insert, Modifiers::SHIFT)]);
    assert_eq!(out.input, b"\x1b[2;5~\x1b[2;2~");
}

#[test]
fn ctrl_backspace_depends_on_the_session() {
    let settings = Settings::default();
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    let bs = vec![key(Key::Backspace, ctrl)];
    // SSH / WSL / Telnet / serial: readline's ^W.
    let out = frame(&ctx, &mut term, &mut state, &settings, false, bs.clone());
    assert_eq!(out.input, vec![0x17]);
    // PowerShell / cmd through ConPTY: ^H (Ctrl+Backspace for PSReadLine and cmd).
    term.set_key_target(super::input::KeyTarget::WindowsConsole);
    let out = frame(&ctx, &mut term, &mut state, &settings, false, bs.clone());
    assert_eq!(out.input, vec![0x08]);
    let fixed = Settings { ctrl_backspace: crate::config::CtrlBackspace::EscDel, ..Settings::default() };
    let out = frame(&ctx, &mut term, &mut state, &fixed, false, bs);
    assert_eq!(out.input, vec![0x1b, 0x7f]);
    // Alt as Meta (on by default except on macOS, where Option types characters) can be turned off.
    let alt = Modifiers::ALT;
    let meta = Settings { alt_is_meta: true, ..Settings::default() };
    let out = frame_mods(&ctx, &mut term, &mut state, &meta, false, alt, vec![Event::Text("b".into())]);
    assert_eq!(out.input, b"\x1bb");
    let plain = Settings { alt_is_meta: false, ..Settings::default() };
    let out = frame_mods(&ctx, &mut term, &mut state, &plain, false, alt, vec![Event::Text("b".into())]);
    assert_eq!(out.input, b"b");
}

#[test]
fn altgr_typed_as_ctrl_alt_types_the_character() {
    // With Alt as Meta (the default except on macOS), as on Windows layouts with AltGr.
    let settings = Settings { alt_is_meta: true, ..Settings::default() };
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    let ctrl_alt = Modifiers::CTRL | Modifiers::ALT | Modifiers::COMMAND;
    crate::keylayout::test_layout::with_german(|| {
        // Left Ctrl+Alt+Q / 7 / 2 on a German keyboard: "@", "{", "²" (Windows' AltGr aliasing).
        let events = vec![key(Key::Q, ctrl_alt), key(Key::Num7, ctrl_alt), key(Key::Num2, ctrl_alt)];
        let out = frame(&ctx, &mut term, &mut state, &settings, false, events);
        assert_eq!(text(&out.input), "@{²");
        // Keys without an AltGr character stay Meta+control chords.
        let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![key(Key::T, ctrl_alt)]);
        assert_eq!(out.input, vec![0x1b, 0x14]);
    });
    // When egui delivers the text itself, it is typed once (not also as a chord).
    let events = vec![key(Key::Q, ctrl_alt), Event::Text("@".into())];
    let out = frame(&ctx, &mut term, &mut state, &settings, false, events);
    assert_eq!(text(&out.input), "@");
}

#[test]
fn mouse_reports_are_local() {
    let settings = Settings::default();
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    term.feeder().feed(b"\x1b[?1000h\x1b[?1006h");
    let p = pos2(100.0, 100.0);
    frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(p)]);

    let none = Modifiers::NONE;
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![button(p, PointerButton::Primary, true, none)]);
    assert!(out.input.is_empty());
    let press = text(&out.local);
    assert!(press.starts_with("\x1b[<0;") && press.ends_with('M'), "{press:?}");
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![button(p, PointerButton::Primary, false, none)]);
    assert!(out.input.is_empty());
    assert_eq!(text(&out.local), press.replace('M', "m"));

    // Releasing with Shift held (the selection override) must still report the release.
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![button(p, PointerButton::Primary, true, none)]);
    assert_eq!(text(&out.local), press);
    let shift = Modifiers::SHIFT;
    let events = vec![button(p, PointerButton::Primary, false, shift)];
    let out = frame_mods(&ctx, &mut term, &mut state, &settings, false, shift, events);
    let release = text(&out.local);
    assert!(release.starts_with("\x1b[<4;") && release.ends_with('m'), "{release:?}");

    // Wheel reports are local too: one line of wheel scrolls three lines.
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![wheel_lines(1.0)]);
    assert!(out.input.is_empty());
    assert_eq!(text(&out.local).matches("\x1b[<64;").count(), 3, "{:?}", text(&out.local));

    // Alternate scroll in the alternate screen sends arrows, also local only.
    term.feeder().feed(b"\x1b[?1000l\x1b[?1049h\x1b[?1007h");
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![wheel_lines(-1.0)]);
    assert!(out.input.is_empty());
    assert_eq!(out.local, b"\x1b[B\x1b[B\x1b[B");
}

#[test]
fn hover_motion_is_reported_in_any_event_mode() {
    let settings = Settings::default();
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    term.feeder().feed(b"\x1b[?1003h\x1b[?1006h");
    let p = pos2(100.0, 100.0);
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(p)]);
    assert!(text(&out.local).starts_with("\x1b[<35;"), "{:?}", text(&out.local));
    // Moving within the same cell reports nothing.
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(p + vec2(0.1, 0.1))]);
    assert!(out.local.is_empty());
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(p + vec2(60.0, 40.0))]);
    assert!(text(&out.local).starts_with("\x1b[<35;"));
    // Click-only tracking (1000) has no hover reports.
    term.feeder().feed(b"\x1b[?1003l\x1b[?1000h");
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(p)]);
    assert!(out.local.is_empty());
}

#[test]
fn focus_reports() {
    let settings = Settings::default();
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    term.feeder().feed(b"\x1b[?1004h");
    let raw = RawInput { focused: false, ..input(vec![]) };
    let out = frame_raw(&ctx, &mut term, &mut state, &settings, false, raw);
    assert_eq!(out.local, b"\x1b[O");
    assert!(out.input.is_empty());
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    assert_eq!(out.local, b"\x1b[I");
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    assert!(out.local.is_empty());
}

#[test]
fn escape_closing_the_context_menu_is_swallowed() {
    let settings = Settings { right_click_paste: false, ..Settings::default() };
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    let p = pos2(200.0, 200.0);
    let none = Modifiers::NONE;
    frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(p)]);
    frame(&ctx, &mut term, &mut state, &settings, false, vec![button(p, PointerButton::Secondary, true, none)]);
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![button(p, PointerButton::Secondary, false, none)]);
    assert!(out.has_focus, "the menu keeps keyboard focus on the terminal");
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![key(Key::Escape, none)]);
    assert!(out.input.is_empty(), "sent {:?}", out.input);
    // The menu is closed now, so the next Escape goes to the remote.
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![key(Key::Escape, none)]);
    assert!(out.has_focus);
    assert_eq!(out.input, b"\x1b");
}

#[test]
fn selection_finishes_when_mouse_mode_starts_mid_drag() {
    let settings = Settings { copy_on_select: false, ..Settings::default() };
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    let alphabet = "abcdefghijklmnopqrstuvwxyz";
    term.feeder().feed(alphabet.as_bytes());
    let (p1, p2) = (pos2(20.0, 12.0), pos2(120.0, 12.0));
    let none = Modifiers::NONE;
    frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(p1)]);
    frame(&ctx, &mut term, &mut state, &settings, false, vec![button(p1, PointerButton::Primary, true, none)]);
    // The application enables mouse reporting while the user is still dragging.
    term.feeder().feed(b"\x1b[?1000h");
    frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(p2)]);
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![button(p2, PointerButton::Primary, false, none)]);
    assert!(out.local.is_empty(), "no report for a press that was not reported");
    let selected = term.selection_text().unwrap_or_default();
    assert!(selected.len() >= 4 && alphabet.contains(&selected), "selected {selected:?}");
    // Not stuck: moving afterwards leaves the selection alone.
    frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(pos2(400.0, 12.0))]);
    assert_eq!(term.selection_text().unwrap_or_default(), selected);
}

#[test]
fn scrollbar_keeps_focus_and_scrolls_with_wheel() {
    let settings = Settings::default();
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    for i in 0..300 {
        term.feeder().feed(format!("line {i}\r\n").as_bytes());
    }
    // Render once so the scrollbar widget exists, then use the wheel over it.
    frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    let bar = pos2(795.0, 300.0);
    frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(bar)]);
    frame(&ctx, &mut term, &mut state, &settings, false, vec![wheel_lines(2.0)]);
    for _ in 0..12 {
        frame(&ctx, &mut term, &mut state, &settings, false, vec![]);
    }
    let offset = term.core.lock().term.grid().display_offset();
    assert!(offset > 0, "wheel over the scrollbar scrolls");

    // Clicking the scrollbar jumps there and leaves keyboard focus on the terminal.
    let none = Modifiers::NONE;
    let top = pos2(795.0, 2.0);
    frame(&ctx, &mut term, &mut state, &settings, false, vec![Event::PointerMoved(top)]);
    frame(&ctx, &mut term, &mut state, &settings, false, vec![button(top, PointerButton::Primary, true, none)]);
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![button(top, PointerButton::Primary, false, none)]);
    assert!(out.has_focus);
    assert!(term.core.lock().term.grid().display_offset() > offset);
    // Tab still reaches the terminal (the focus-lock filter survived).
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![key(Key::Tab, none)]);
    let out2 = frame(&ctx, &mut term, &mut state, &settings, false, vec![key(Key::Tab, none)]);
    assert!(out.has_focus && out2.has_focus);
    assert_eq!(out.input, b"\t");
    assert_eq!(out2.input, b"\t");
}

#[test]
fn ctrl_alt_letter_is_meta_control() {
    let settings = Settings { alt_is_meta: true, ..Settings::default() };
    let (ctx, mut term, mut state, _rx) = focused(&settings);
    let ctrl_alt = Modifiers::CTRL | Modifiers::ALT;
    let out = frame(&ctx, &mut term, &mut state, &settings, false, vec![key(Key::Q, ctrl_alt)]);
    assert_eq!(out.input, vec![0x1b, 0x11]);
}

#[test]
fn sync_updates_time_out_without_rendering() {
    let (_ctx, term, _rx) = setup();
    let feeder = term.feeder();
    // Begin a synchronized update that never ends: output is held back...
    feeder.feed(b"\x1b[?2026hpending");
    assert!(!term.buffer_text().contains("pending"));
    assert!(term.poll_sync().is_some(), "a flush is scheduled");
    // ...until the timeout, which the app drives through poll_sync().
    std::thread::sleep(std::time::Duration::from_millis(250));
    assert!(term.poll_sync().is_none());
    assert!(term.buffer_text().contains("pending"));
}
