//! Import bookmarks (sessions) and terminal colors from a MobaXterm.ini file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::{Palette, Rgb8};
use crate::session::{
    normalize_folder, FileParams, FtpParams, JumpHost, RdpParams, SerialParams, Session, SessionKind,
    ShellParams, SshParams, TelnetParams, VncParams, WslParams,
};

#[derive(Debug, Default)]
pub struct ImportResult {
    pub sessions: Vec<Session>,
    pub skipped: Vec<String>,
    pub palette: Option<Palette>,
    pub font_size: Option<f32>,
}

/// Usual locations of MobaXterm.ini (installed and portable editions).
pub fn candidate_ini_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(docs) = dirs::document_dir() {
        paths.push(docs.join("MobaXterm").join("MobaXterm.ini"));
    }
    if let Some(appdata) = dirs::config_dir() {
        paths.push(appdata.join("MobaXterm").join("MobaXterm.ini"));
    }
    for pf in ["C:\\Program Files (x86)", "C:\\Program Files"] {
        paths.push(Path::new(pf).join("Mobatek").join("MobaXterm").join("MobaXterm.ini"));
    }
    // Most recently modified first: that is the configuration MobaXterm is actually using.
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = paths
        .into_iter()
        .filter(|p| p.is_file())
        .map(|p| {
            let modified = std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (modified, p)
        })
        .collect();
    found.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    found.dedup_by(|a, b| a.1 == b.1);
    found.into_iter().map(|(_, p)| p).collect()
}

/// MobaXterm.ini is usually ANSI (Windows-1252) encoded; accept UTF-8 too.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Parse an INI file into ordered sections of ordered key/value pairs.
pub fn parse_ini(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            sections.push((trimmed[1..trimmed.len() - 1].to_owned(), Vec::new()));
            continue;
        }
        if let Some((key, value)) = line.split_once('=') && let Some((_, entries)) = sections.last_mut() {
            entries.push((key.trim().to_owned(), value.to_owned()));
        }
    }
    sections
}

/// The keyboard settings of a MobaXterm.ini.
#[derive(Debug, PartialEq)]
pub struct MobaHotkeys {
    /// `[HotKeys]`: (hotkey name, keys) pairs such as `("Paste in terminal",
    /// "Ctrl + Shift + V")`. MobaXterm only writes the hotkeys the user changed.
    pub hotkeys: Vec<(String, String)>,
    /// `PasteUsingShiftInsert` (on unless set to 0): Shift+Insert pastes whatever
    /// the "Paste in terminal" hotkey is.
    pub shift_insert_pastes: bool,
}

pub fn parse_hotkeys(text: &str) -> MobaHotkeys {
    let sections = parse_ini(text);
    let hotkeys = sections
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("HotKeys"))
        .flat_map(|(_, entries)| entries)
        .map(|(k, v)| (k.clone(), v.trim().to_owned()))
        .collect();
    let shift_insert_pastes = !sections
        .iter()
        .flat_map(|(_, entries)| entries)
        .any(|(k, v)| k.eq_ignore_ascii_case("PasteUsingShiftInsert") && v.trim() == "0");
    MobaHotkeys { hotkeys, shift_insert_pastes }
}

/// [`parse_hotkeys`] of a MobaXterm.ini file.
pub fn hotkeys_from_file(path: &Path) -> anyhow::Result<MobaHotkeys> {
    Ok(parse_hotkeys(&decode(&std::fs::read(path)?)))
}

pub fn import_file(path: &Path) -> anyhow::Result<ImportResult> {
    let bytes = std::fs::read(path)?;
    let text = decode(&bytes);
    let drive = path
        .to_string_lossy()
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic())
        .unwrap_or('C');
    Ok(import_text(&text, drive))
}

pub fn import_text(text: &str, current_drive: char) -> ImportResult {
    let sections = parse_ini(text);
    let mut result = ImportResult::default();

    for (name, entries) in &sections {
        let is_bookmarks = name == "Bookmarks"
            || name
                .strip_prefix("Bookmarks_")
                .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
        if is_bookmarks {
            let folder = entries
                .iter()
                .find(|(k, _)| k == "SubRep")
                .map(|(_, v)| normalize_folder(v))
                .unwrap_or_default();
            for (key, value) in entries {
                if key == "SubRep" || key == "ImgNum" {
                    continue;
                }
                match parse_bookmark(key, value, current_drive) {
                    Some(mut session) => {
                        session.folder = folder.clone();
                        result.sessions.push(session);
                    }
                    None => result.skipped.push(key.clone()),
                }
            }
        } else if name == "Colors" {
            result.palette = parse_colors(entries);
        } else if name == "Font" {
            // MobaXterm stores the size in points; egui works in logical pixels (96 dpi).
            if let Some((_, v)) = entries.iter().find(|(k, _)| k == "FontHeight2")
                && let Ok(pt) = v.trim().parse::<f32>()
                && pt > 0.0
            {
                result.font_size = Some((pt * 96.0 / 72.0).round().clamp(6.0, 48.0));
            }
        }
    }
    // A per-session size equal to the global default is not a real override.
    let default_px = result.font_size.unwrap_or((10.0f32 * 96.0 / 72.0).round());
    for s in &mut result.sessions {
        if s.font_size == Some(default_px) {
            s.font_size = None;
        }
    }
    result
}

fn parse_colors(entries: &[(String, String)]) -> Option<Palette> {
    let map: BTreeMap<&str, &str> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let rgb = |key: &str| -> Option<Rgb8> {
        let parts: Vec<u8> = map
            .get(key)?
            .split(',')
            .filter_map(|p| p.trim().parse().ok())
            .collect();
        (parts.len() == 3).then(|| [parts[0], parts[1], parts[2]])
    };
    let names = [
        "Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White",
    ];
    let mut palette = Palette::mobaxterm();
    palette.name = "Imported from MobaXterm".into();
    let mut found = false;
    for (i, n) in names.iter().enumerate() {
        if let Some(c) = rgb(n) {
            palette.ansi[i] = c;
            found = true;
        }
        if let Some(c) = rgb(&format!("Bold{n}")) {
            palette.ansi[i + 8] = c;
            found = true;
        }
    }
    if let Some(c) = rgb("ForegroundColour") {
        palette.foreground = c;
        found = true;
    }
    if let Some(c) = rgb("BackgroundColour") {
        palette.background = c;
        found = true;
    }
    if let Some(c) = rgb("CursorColour") {
        palette.cursor = c;
    }
    found.then_some(palette)
}

/// Expand MobaXterm path placeholders such as `_MyDocuments_\key`. On macOS and
/// Linux the Windows separators after a folder placeholder become `/`.
pub fn expand_path(path: &str, current_drive: char) -> String {
    let mut out = path.to_owned();
    let mut in_folder = false;
    let home = dirs::home_dir();
    let in_home = |name: &str| home.as_ref().map(|h| h.join(name));
    let replacements: [(&str, Option<PathBuf>); 5] = [
        ("_MyDocuments_", dirs::document_dir().or_else(|| in_home("Documents"))),
        ("_ProfileDir_", home.clone()),
        ("_AppDataDir_", dirs::config_dir()),
        ("_Desktop_", dirs::desktop_dir().or_else(|| in_home("Desktop"))),
        ("_DesktopDir_", dirs::desktop_dir().or_else(|| in_home("Desktop"))),
    ];
    for (token, dir) in replacements {
        if let Some(dir) = dir.filter(|_| out.contains(token)) {
            out = out.replace(token, &dir.to_string_lossy());
            in_folder = true;
        }
    }
    out = out.replace("_CurrentDrive_", &current_drive.to_string());
    if in_folder && !cfg!(windows) {
        out = out.replace('\\', "/");
    }
    out
}

fn moba_bool(v: Option<&&str>, default: bool) -> bool {
    match v.map(|s| s.trim()) {
        Some("-1") | Some("1") => true,
        Some("0") => false,
        _ => default,
    }
}

/// Parse one bookmark value, e.g.
/// `#109#0%192.0.2.10%22%root%%-1%-1%%%%%0%0%0%_MyDocuments_\key2%%-1%...#MobaFont%10%...#0# #-1`
pub fn parse_bookmark(name: &str, value: &str, current_drive: char) -> Option<Session> {
    let value = value.trim();
    let body = value.strip_prefix('#')?;
    let parts: Vec<&str> = body.split('#').collect();
    if parts.len() < 2 {
        return None;
    }
    let fields: Vec<&str> = parts[1].split('%').collect();
    let session_type: u32 = fields.first()?.trim().parse().ok()?;
    let f = |i: usize| fields.get(i).map(|s| s.trim()).unwrap_or("");
    let port = |i: usize, default: u16| f(i).parse::<u16>().ok().filter(|p| *p != 0).unwrap_or(default);

    let kind = match session_type {
        // SSH and SFTP share the same layout for the leading fields.
        0 | 7 => {
            let host = f(1).to_owned();
            if host.is_empty() {
                return None;
            }
            let mut params = SshParams {
                host,
                port: port(2, 22),
                username: f(3).to_owned(),
                ..Default::default()
            };
            if session_type == 0 {
                params.x11_forwarding = moba_bool(fields.get(5), false);
                params.compression = moba_bool(fields.get(6), true);
                params.remote_command = f(7).to_owned();
                let gw_host = f(8);
                if !gw_host.is_empty() {
                    params.use_jump_host = true;
                    params.jump = JumpHost {
                        host: gw_host.to_owned(),
                        port: port(9, 22),
                        username: f(10).to_owned(),
                        private_key: String::new(),
                    };
                }
                let key = f(14);
                if !key.is_empty() {
                    params.private_key = expand_path(key, current_drive);
                }
                SessionKind::Ssh(params)
            } else {
                SessionKind::Sftp(params)
            }
        }
        1 => {
            let host = f(1).to_owned();
            if host.is_empty() {
                return None;
            }
            SessionKind::Telnet(TelnetParams {
                host,
                port: port(2, 23),
            })
        }
        4 => {
            let host = f(1).to_owned();
            if host.is_empty() {
                return None;
            }
            SessionKind::Rdp(RdpParams {
                host,
                port: port(2, 3389),
                username: f(3).to_owned(),
                ..Default::default()
            })
        }
        5 => {
            let host = f(1).to_owned();
            if host.is_empty() {
                return None;
            }
            SessionKind::Vnc(VncParams {
                host,
                port: port(2, 5900),
            })
        }
        8 => {
            let mut params = SerialParams::default();
            let com = fields.iter().find_map(|field| extract_com_port(field));
            if let Some(com) = com {
                params.port = com;
            }
            if let Ok(baud) = f(2).parse::<u32>() && baud >= 50 {
                params.baud = baud;
            }
            SessionKind::Serial(params)
        }
        6 => {
            let host = f(1).to_owned();
            if host.is_empty() {
                return None;
            }
            SessionKind::Ftp(FtpParams {
                host,
                port: port(2, 21),
                username: f(3).to_owned(),
                ..Default::default()
            })
        }
        9 => SessionKind::File(FileParams {
            path: expand_path(f(1), current_drive),
        }),
        10 => SessionKind::Shell(ShellParams::default()),
        14 => SessionKind::Wsl(WslParams::default()),
        _ => return None,
    };

    let mut session = Session::new(kind);
    session.name = name.trim().to_owned();
    if let Some(comment) = parts.get(4) {
        session.comment = comment.trim().to_owned();
    }
    // Terminal settings: font name, size (points), ...
    if let Some(term) = parts.get(2) {
        let tf: Vec<&str> = term.split('%').collect();
        if let Some(pt) = tf.get(1).and_then(|s| s.trim().parse::<f32>().ok()) && pt > 0.0 {
            // Overrides equal to the INI-wide default are dropped by import_text.
            session.font_size = Some((pt * 96.0 / 72.0).round().clamp(6.0, 48.0));
        }
    }
    Some(session)
}

fn extract_com_port(field: &str) -> Option<String> {
    let upper = field.to_ascii_uppercase();
    let idx = upper.find("COM")?;
    let digits: String = upper[idx + 3..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    (!digits.is_empty()).then(|| format!("COM{digits}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\n\
192.0.2.10 (lab)=#109#0%192.0.2.10%22%root%%-1%-1%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10%0%0%-1%15%236,236,236%30,30,30%180,180,192%0%-1%0%%xterm%-1%-1%_Std_Colors_0_%80%24%0%1%-1%<none>%%0%0%-1#0# #-1\r\n\
staging=#109#0%198.51.100.20%22%root%%-1%-1%%%%%0%0%0%_MyDocuments_\\key2%%-1%0%0%0%%1080%%0%0%1%#MobaFont%10%0%0%-1%15%236,236,236%30,30,30%180,180,192%0%-1%0%%xterm%-1%0%_Std_Colors_0_%80%24%0%1%-1%<none>%%0%0%-1%-1#0# #-1\r\n\
web server=#109#0%198.51.100.30%22%root%%-1%0%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10%0%0%0%15%236,236,236%30,30,30%180,180,192%0%-1%0%%xterm%-1%-1%_Std_Colors_0_%80%24%0%1%-1%<none>%%0%0%-1#0# #-1\r\n\
localhost=#128#5%localhost%9999%-1%0%%%%%-1%0#MobaFont%10%0%0%-1%15%236,236,236%30,30,30%180,180,192%0%-1%0%%xterm%-1%-1%_Std_Colors_0_%80%24%0%1%-1%<none>%%0%0%-1#0# #-1\r\n\
WSL-Ubuntu=#105#14%1%\r\n\
jumped=#109#0%192.0.2.1%2222%admin%%0%-1%htop%bastion.example%2200%jumper%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10%0%0%-1%15%236,236,236%30,30,30%180,180,192%0%-1%0%%xterm%-1%-1%_Std_Colors_0_%80%24%0%1%-1%<none>%%0%0%-1#0#a comment#-1\r\n\
weird=#999#42%x\r\n\
\r\n[Bookmarks_1]\r\nSubRep=Work\\Sub\r\nImgNum=41\r\n\
build-box=#109#0%203.0.113.40%22%root%%-1%-1%%%%%0%0%0%_CurrentDrive_:\\run\\media\\key2%%-1%0%0%0%%1080%%0%0%1%%0%%%%0%-1%-1%0%%#MobaFont%12%0%0%-1%15%236,236,236%30,30,30%180,180,192%0%-1%0%%xterm%-1%0%_Std_Colors_0_%80%24%0%1%-1%<none>%%0%0%-1%-1%#0# #-1\r\n\
\r\n[Colors]\r\nBlack=30,30,30\r\nRed=255,96,96\r\nBoldWhite=204,204,204\r\nForegroundColour=236,236,236\r\nBackgroundColour=30,30,30\r\nCursorColour=180,180,192\r\n\
[Font]\r\nFontHeight2=12\r\n";

    #[test]
    fn imports_mobaxterm_bookmarks() {
        let result = import_text(SAMPLE, 'D');
        let by_name = |n: &str| result.sessions.iter().find(|s| s.name == n).unwrap();

        match &by_name("192.0.2.10 (lab)").kind {
            SessionKind::Ssh(p) => {
                assert_eq!(p.host, "192.0.2.10");
                assert_eq!(p.port, 22);
                assert_eq!(p.username, "root");
                assert!(p.x11_forwarding);
                assert!(p.compression);
                assert!(p.private_key.is_empty());
                assert!(!p.use_jump_host);
            }
            k => panic!("unexpected {k:?}"),
        }
        assert_eq!(by_name("192.0.2.10 (lab)").folder, "");
        // 10 pt differs from this INI's 12 pt default, so it stays an override (13 px).
        assert_eq!(by_name("192.0.2.10 (lab)").font_size, Some(13.0));

        match &by_name("staging").kind {
            SessionKind::Ssh(p) => {
                assert!(p.private_key.ends_with("key2"));
                assert!(!p.private_key.contains("_MyDocuments_"));
            }
            k => panic!("unexpected {k:?}"),
        }
        match &by_name("web server").kind {
            SessionKind::Ssh(p) => assert!(!p.compression),
            k => panic!("unexpected {k:?}"),
        }
        match &by_name("localhost").kind {
            SessionKind::Vnc(p) => assert_eq!((p.host.as_str(), p.port), ("localhost", 9999)),
            k => panic!("unexpected {k:?}"),
        }
        match &by_name("WSL-Ubuntu").kind {
            SessionKind::Wsl(p) => assert!(p.distro.is_empty()),
            k => panic!("unexpected {k:?}"),
        }
        let jumped = by_name("jumped");
        assert_eq!(jumped.comment, "a comment");
        match &jumped.kind {
            SessionKind::Ssh(p) => {
                assert_eq!(p.port, 2222);
                assert!(!p.x11_forwarding);
                assert_eq!(p.remote_command, "htop");
                assert!(p.use_jump_host);
                assert_eq!(p.jump.host, "bastion.example");
                assert_eq!(p.jump.port, 2200);
                assert_eq!(p.jump.username, "jumper");
            }
            k => panic!("unexpected {k:?}"),
        }

        let build = by_name("build-box");
        assert_eq!(build.folder, "Work/Sub");
        // 12 pt equals the INI default (FontHeight2=12), so no per-session override.
        assert_eq!(build.font_size, None);
        match &build.kind {
            SessionKind::Ssh(p) => assert_eq!(p.private_key, "D:\\run\\media\\key2"),
            k => panic!("unexpected {k:?}"),
        }

        assert_eq!(result.skipped, vec!["weird".to_owned()]);
        let palette = result.palette.unwrap();
        assert_eq!(palette.ansi[1], [255, 96, 96]);
        assert_eq!(palette.ansi[15], [204, 204, 204]);
        assert_eq!(palette.foreground, [236, 236, 236]);
        assert_eq!(result.font_size, Some(16.0));
    }

    #[test]
    fn decodes_ansi_files() {
        let bytes = b"[Bookmarks]\r\nSubRep=Caf\xe9\r\nsrv=#109#0%h%22%%\r\n";
        let text = decode(bytes);
        let result = import_text(&text, 'C');
        assert_eq!(result.sessions[0].folder, "Café");
    }

    /// Run with `cargo test import_installed -- --ignored --nocapture` to parse the
    /// MobaXterm.ini files present on this machine (read-only).
    #[test]
    #[ignore]
    fn import_installed_ini_files() {
        for path in candidate_ini_paths() {
            let r = import_file(&path).unwrap();
            println!("{}: {} sessions, skipped {:?}, palette: {}, font: {:?}", path.display(), r.sessions.len(), r.skipped, r.palette.is_some(), r.font_size);
            for s in &r.sessions {
                println!("  [{}] {} -> {:?} {}", s.folder, s.name, s.session_type(), s.target_label());
                s.validate().unwrap();
            }
        }
    }

    #[test]
    fn hotkeys_section_is_read_and_mapped() {
        let ini = "[Bookmarks]\r\nSubRep=\r\n[HotKeys]\r\nPaste in terminal=Ctrl + Shift + V\r\nClose current tab=Ctrl+Shift+F4\r\nStart the X server=\r\n[Misc]\r\nPasteUsingShiftInsert=0\r\n[Colors]\r\nBlack=0,0,0\r\n";
        let parsed = parse_hotkeys(ini);
        assert_eq!(
            parsed.hotkeys,
            vec![
                ("Paste in terminal".to_owned(), "Ctrl + Shift + V".to_owned()),
                ("Close current tab".to_owned(), "Ctrl+Shift+F4".to_owned()),
                ("Start the X server".to_owned(), String::new()),
            ]
        );
        assert!(!parsed.shift_insert_pastes);
        let mut overrides = BTreeMap::new();
        let report = crate::keybinds::import_moba_hotkeys(&mut overrides, &parsed.hotkeys, parsed.shift_insert_pastes);
        assert_eq!(report.applied.len(), 2);
        assert_eq!(report.skipped, vec!["Start the X server".to_owned()]);
        // MobaXterm's Ctrl keys become Cmd on macOS, where the Mac standards (Cmd+V, Cmd+W) stay first.
        let strings = |v: &[&str]| Some(v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let (paste, close): (&[&str], &[&str]) = if crate::keybinds::MAC {
            (&["Cmd+V", "Cmd+Shift+V"], &["Cmd+W", "Cmd+Shift+F4", "Cmd+Shift+W"])
        } else {
            (&["Ctrl+Shift+V"], &["Ctrl+Shift+F4", "Ctrl+Shift+W"])
        };
        assert_eq!(overrides.get("paste").cloned(), strings(paste));
        assert_eq!(overrides.get("close_tab").cloned(), strings(close));
        let none = parse_hotkeys("[Bookmarks]\r\nx=y\r\n");
        assert!(none.hotkeys.is_empty() && none.shift_insert_pastes);
    }

    /// The user's own MobaXterm.ini (read-only): `cargo test hotkeys_installed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn hotkeys_installed_ini_files() {
        for path in candidate_ini_paths() {
            let parsed = hotkeys_from_file(&path).unwrap();
            let mut overrides = BTreeMap::new();
            let report = crate::keybinds::import_moba_hotkeys(&mut overrides, &parsed.hotkeys, parsed.shift_insert_pastes);
            println!("{}: {parsed:?}\n  -> {overrides:?}\n  skipped {:?}", path.display(), report.skipped);
        }
    }

    #[test]
    fn com_port_extraction() {
        assert_eq!(extract_com_port("COM3  (USB Serial Port)"), Some("COM3".into()));
        assert_eq!(extract_com_port("-1"), None);
    }
}
