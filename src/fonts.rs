//! Terminal font discovery, validation and installation into egui. Falls back to the
//! built-in Hack font when a configured font is missing or unreadable.

use egui::{FontData, FontDefinitions, FontFamily, FontId};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

pub const TERM_FAMILY: &str = "rustxterm-terminal";
pub const BUILTIN_FONT: &str = "Hack (built-in)";

/// Monospace fonts we know how to find, with their usual file names.
const CANDIDATES: &[(&str, &[&str])] = &[
    ("Consolas", &["consola.ttf"]),
    ("Cascadia Mono", &["CascadiaMono.ttf"]),
    ("Cascadia Code", &["CascadiaCode.ttf"]),
    ("SF Mono", &["SFNSMono.ttf", "SFMono-Regular.otf"]),
    ("Menlo", &["Menlo.ttc"]),
    ("Monaco", &["Monaco.ttf"]),
    ("Lucida Console", &["lucon.ttf"]),
    ("Courier New", &["cour.ttf", "Courier New.ttf"]),
    ("DejaVu Sans Mono", &["DejaVuSansMono.ttf"]),
    ("JetBrains Mono", &["JetBrainsMono-Regular.ttf", "JetBrainsMono[wght].ttf"]),
    ("Fira Code", &["FiraCode-Regular.ttf", "FiraCode[wght].ttf"]),
    ("Fira Mono", &["FiraMono-Regular.ttf"]),
    ("Source Code Pro", &["SourceCodePro-Regular.ttf"]),
    ("Ubuntu Mono", &["UbuntuMono-R.ttf", "UbuntuMono-Regular.ttf"]),
    ("Noto Sans Mono", &["NotoSansMono-Regular.ttf", "NotoSansMono[wdth,wght].ttf"]),
    ("Hack", &["Hack-Regular.ttf"]),
    ("Liberation Mono", &["LiberationMono-Regular.ttf"]),
];

/// The terminal font used until one is chosen: the platform's own first.
const DEFAULT_ORDER: &[&str] = if cfg!(windows) {
    &["Cascadia Mono", "JetBrains Mono", "Consolas", "DejaVu Sans Mono"]
} else if cfg!(target_os = "macos") {
    &["SF Mono", "Menlo", "JetBrains Mono", "Monaco"]
} else {
    &["JetBrains Mono", "DejaVu Sans Mono", "Ubuntu Mono", "Noto Sans Mono", "Liberation Mono"]
};

/// The native-looking UI font (first found).
const UI_FONTS: &[&str] = if cfg!(windows) {
    &["segoeui.ttf"]
} else if cfg!(target_os = "macos") {
    &["SFNS.ttf", "SFNSText.ttf", "HelveticaNeue.ttc"]
} else {
    &["NotoSans-Regular.ttf", "NotoSans[wdth,wght].ttf", "Ubuntu-R.ttf", "Cantarell-Regular.otf", "DejaVuSans.ttf"]
};

/// Symbol coverage (arrows, box drawing, check marks): every one found is used.
const SYMBOL_FONTS: &[&str] = if cfg!(windows) {
    &["seguisym.ttf"]
} else if cfg!(target_os = "macos") {
    &["Apple Symbols.ttf"]
} else {
    &["DejaVuSans.ttf", "NotoSansSymbols2-Regular.ttf"]
};

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = dirs::home_dir();
    if cfg!(windows) {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        dirs.push(windir.join("Fonts"));
        if let Some(local) = dirs::data_local_dir() {
            dirs.push(local.join(r"Microsoft\Windows\Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        dirs.extend(home.map(|h| h.join("Library/Fonts")));
        dirs.push(PathBuf::from("/Library/Fonts"));
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        // SF Mono ships inside Terminal.app on older macOS versions.
        dirs.push(PathBuf::from("/System/Applications/Utilities/Terminal.app/Contents/Resources/Fonts"));
    } else {
        if let Some(home) = home {
            dirs.push(home.join(".local/share/fonts"));
            dirs.push(home.join(".fonts"));
        }
        let data_dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
        let data_dirs = data_dirs.split(':').filter(|d| !d.is_empty());
        for dir in data_dirs.chain(["/usr/local/share", "/usr/share"]) {
            let fonts = Path::new(dir).join("fonts");
            if !dirs.contains(&fonts) {
                dirs.push(fonts);
            }
        }
    }
    dirs
}

/// Font files in the font folders by lowercase file name, found once. Folders
/// are searched recursively: Linux keeps fonts in per-package subfolders.
fn font_files() -> &'static HashMap<String, PathBuf> {
    static FILES: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
    FILES.get_or_init(|| {
        let mut files = HashMap::new();
        let mut stack: Vec<(PathBuf, u32)> = font_dirs().into_iter().rev().map(|d| (d, 0)).collect();
        while let Some((dir, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth < 4 {
                        stack.push((path, depth + 1));
                    }
                } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    files.entry(name.to_lowercase()).or_insert(path);
                }
            }
        }
        files
    })
}

fn find_font_file(file_names: &[&str]) -> Option<PathBuf> {
    let files = font_files();
    file_names.iter().find_map(|name| files.get(&name.to_lowercase()).cloned())
}

/// All usable terminal fonts: (display name, file path or None for the built-in font).
pub fn available_fonts() -> Vec<(String, Option<PathBuf>)> {
    let mut out: Vec<(String, Option<PathBuf>)> = CANDIDATES
        .iter()
        .filter_map(|(name, files)| find_font_file(files).map(|p| (name.to_string(), Some(p))))
        .collect();
    out.push((BUILTIN_FONT.to_owned(), None));
    out
}

pub fn default_font_name() -> String {
    for preferred in DEFAULT_ORDER {
        if let Some((_, files)) = CANDIDATES.iter().find(|(n, _)| n == preferred) && find_font_file(files).is_some() {
            return (*preferred).to_owned();
        }
    }
    BUILTIN_FONT.to_owned()
}

fn font_path_for(name: &str) -> Option<PathBuf> {
    if name == BUILTIN_FONT {
        return None;
    }
    if let Some((_, files)) = CANDIDATES.iter().find(|(n, _)| *n == name) {
        return find_font_file(files);
    }
    // Custom path typed by the user.
    let p = PathBuf::from(name);
    p.is_file().then_some(p)
}

/// Whether egui can parse `bytes` as a TTF/OTF font. egui panics on fonts it can't
/// parse, so everything handed to [`FontDefinitions`] must pass this check first.
pub fn is_valid_font(bytes: &[u8]) -> bool {
    // The same parse epaint performs (index 0, as with `FontData::from_owned`).
    skrifa::FontRef::from_index(bytes, 0).is_ok()
}

/// Read a font file, returning its bytes only if egui can use them.
fn load_font(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    is_valid_font(&bytes).then_some(bytes)
}

/// Whether a terminal font setting (known font name or file path) can be loaded.
/// The built-in font always can.
pub fn font_file_is_usable(name_or_path: &str) -> bool {
    name_or_path == BUILTIN_FONT || font_path_for(name_or_path).and_then(|p| load_font(&p)).is_some()
}

/// Install UI and terminal fonts into the egui context. Fonts that are missing or
/// can't be parsed are skipped (the terminal then uses the built-in Hack font).
pub fn install_fonts(ctx: &egui::Context, terminal_font: &str) {
    let mut defs = FontDefinitions::default();

    // Native-looking UI font (Segoe UI, SF Pro, Noto Sans), keeping egui's fonts as fallback.
    if let Some(bytes) = UI_FONTS.iter().find_map(|f| find_font_file(&[f]).and_then(|p| load_font(&p))) {
        defs.font_data
            .insert("ui-font".into(), Arc::new(FontData::from_owned(bytes)));
        if let Some(fam) = defs.families.get_mut(&FontFamily::Proportional) {
            fam.insert(0, "ui-font".into());
        }
    }
    // Symbol coverage (arrows, box drawing, check marks) for both UI and terminal.
    let mut symbol_fonts = Vec::new();
    for file in SYMBOL_FONTS {
        if let Some(bytes) = find_font_file(&[file]).and_then(|p| load_font(&p)) {
            let key = format!("symbols-{file}");
            defs.font_data
                .insert(key.clone(), Arc::new(FontData::from_owned(bytes)));
            symbol_fonts.push(key);
        }
    }

    let mut term_chain: Vec<String> = Vec::new();
    if let Some(bytes) = font_path_for(terminal_font).and_then(|p| load_font(&p)) {
        defs.font_data
            .insert("term-font".into(), Arc::new(FontData::from_owned(bytes)));
        term_chain.push("term-font".into());
    }
    // Fall back to the monospace chain (Hack, then emoji/icon fonts).
    let mono = defs
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    for f in mono {
        if !term_chain.contains(&f) {
            term_chain.push(f);
        }
    }
    term_chain.extend(symbol_fonts.iter().cloned());
    defs.families
        .insert(FontFamily::Name(TERM_FAMILY.into()), term_chain);

    if let Some(fam) = defs.families.get_mut(&FontFamily::Proportional) {
        fam.extend(symbol_fonts.iter().cloned());
    }
    ctx.set_fonts(defs);
}

pub fn term_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(TERM_FAMILY.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garbage_bytes_are_rejected() {
        assert!(!is_valid_font(b""));
        assert!(!is_valid_font(b"definitely not a font file"));
        // A TrueType signature followed by a truncated table directory.
        assert!(!is_valid_font(&[0, 1, 0, 0, 0, 9, 0, 0]));
    }

    #[test]
    fn builtin_and_system_fonts_are_accepted() {
        for data in FontDefinitions::default().font_data.values() {
            assert!(is_valid_font(data.bytes()));
        }
        assert!(font_file_is_usable(BUILTIN_FONT));
        let Some(path) = find_font_file(&["consola.ttf", "DejaVuSansMono.ttf", "Menlo.ttc"]) else {
            return; // No well-known system font on this machine.
        };
        assert!(is_valid_font(&std::fs::read(&path).unwrap()));
        assert!(font_file_is_usable(&path.to_string_lossy()));
    }

    #[test]
    fn unusable_font_file_falls_back_instead_of_panicking() {
        let path = std::env::temp_dir().join(format!("rustxterm-bad-font-{}.ttf", std::process::id()));
        std::fs::write(&path, b"definitely not a font file").unwrap();
        let name = path.to_string_lossy().into_owned();
        assert!(!font_file_is_usable(&name));
        assert!(!font_file_is_usable(r"C:\no\such\font.ttf"));

        let ctx = egui::Context::default();
        install_fonts(&ctx, &name);
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label(egui::RichText::new("abc").font(term_font(14.0)));
        })
        .drop_without_applying_deltas();
        let _ = std::fs::remove_file(&path);
    }
}
