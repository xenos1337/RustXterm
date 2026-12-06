//! System clipboard access, plus the X11/Wayland PRIMARY selection on Linux.

/// Thin wrapper over the OS clipboard that degrades gracefully when unavailable.
pub struct Clipboard {
    inner: Option<arboard::Clipboard>,
}

impl Clipboard {
    pub fn new() -> Self {
        Clipboard {
            inner: arboard::Clipboard::new().ok(),
        }
    }

    fn handle(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.inner.is_none() {
            self.inner = arboard::Clipboard::new().ok();
        }
        self.inner.as_mut()
    }

    pub fn get(&mut self) -> Option<String> {
        self.handle()?.get_text().ok().filter(|t| !t.is_empty())
    }

    pub fn set(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(cb) = self.handle() && cb.set_text(text.to_owned()).is_err() {
            // The clipboard may be held by another process; retry once with a fresh handle.
            self.inner = arboard::Clipboard::new().ok();
            if let Some(cb) = self.inner.as_mut() {
                let _ = cb.set_text(text.to_owned());
            }
        }
    }
}

/// Whether the platform has a PRIMARY selection (Linux: select to copy,
/// middle-click to paste, as in every X11 and Wayland terminal).
pub const HAS_PRIMARY: bool = cfg!(all(unix, not(target_os = "macos")));

impl Clipboard {
    /// Make `text` the PRIMARY selection (Linux; elsewhere nothing happens).
    pub fn set_primary(&mut self, text: &str) {
        if HAS_PRIMARY && !text.is_empty() && let Some(cb) = self.handle() {
            primary::set(cb, text);
        }
    }

    /// What middle-click pastes: the PRIMARY selection on Linux, else the clipboard.
    pub fn get_primary(&mut self) -> Option<String> {
        let primary = if HAS_PRIMARY { self.handle().and_then(primary::get) } else { None };
        primary.filter(|t| !t.is_empty()).or_else(|| self.get())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod primary {
    use arboard::{GetExtLinux, LinuxClipboardKind, SetExtLinux};

    pub fn set(cb: &mut arboard::Clipboard, text: &str) {
        let _ = cb.set().clipboard(LinuxClipboardKind::Primary).text(text.to_owned());
    }

    pub fn get(cb: &mut arboard::Clipboard) -> Option<String> {
        cb.get().clipboard(LinuxClipboardKind::Primary).text().ok()
    }
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
mod primary {
    pub fn set(_cb: &mut arboard::Clipboard, _text: &str) {}

    pub fn get(_cb: &mut arboard::Clipboard) -> Option<String> {
        None
    }
}

/// Needs a display: `cargo test primary_selection -- --ignored` (Linux).
#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn primary_selection_is_separate_from_the_clipboard() {
        let mut cb = Clipboard::new();
        cb.set("from the clipboard");
        cb.set_primary("selected text");
        assert_eq!(cb.get_primary().as_deref(), Some("selected text"));
        assert_eq!(cb.get().as_deref(), Some("from the clipboard"));
    }
}
