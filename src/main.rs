//! RustXterm: a remote terminal and session manager with a built-in SFTP browser.
//!
//! Entry point: parses the command line and starts the eframe window. The UI lives in
//! [`app`], the session backends (local shells, SSH, Telnet, serial, file browsers) in
//! [`backend`], and the terminal emulator widget in [`terminal`].

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backend;
mod clipboard;
mod config;
mod dialogs;
mod filebrowser;
mod fonts;
mod fs;
mod icon;
mod icons;
mod keybinds;
mod keylayout;
mod launch;
mod mobaimport;
mod motion;
mod secrets;
mod session;
mod terminal;
mod theme;
mod ui_kit;
mod update;
mod util;

fn main() -> eframe::Result<()> {
    // The staged update must start without opening a window or touching settings.
    if std::env::args_os().skip(1).eq([std::ffi::OsStr::new("--version")]) {
        println!("RustXterm {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // A GUI installer has no stdout. Report the exact version match by exit code.
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-update")) {
        if !std::env::args_os().skip(2).eq([std::ffi::OsStr::new(env!("CARGO_PKG_VERSION"))]) {
            std::process::exit(1);
        }
        // The installer must distinguish success from programs which
        // ignore the argument and return zero (see rustxterm.iss).
        std::process::exit(73);
    }

    // Start the network runtime before any window exists.
    let _ = util::runtime();
    let settings = config::Settings::load();
    let args: Vec<String> = std::env::args().skip(1).collect();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustXterm")
            .with_app_id("rustxterm")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0])
            .with_icon(std::sync::Arc::new(icon::app_icon())),
        // Ctrl+C / Ctrl+V / Shift+Insert ... arrive as key presses: terminals and the
        // shortcut table need the real keys. The app turns them back into
        // copy/cut/paste for text fields (see `app::shortcuts`).
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "RustXterm",
        options,
        Box::new(move |cc| Ok(Box::new(app::RustXtermApp::new(cc, settings, args)))),
    )
}
