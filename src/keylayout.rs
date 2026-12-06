//! What the active keyboard layout types for a key pressed with Ctrl+Alt.
//!
//! Windows treats Ctrl+Alt as AltGr: on a German layout Ctrl+Alt+Q types "@" and
//! Ctrl+Alt+7 types "{", in every application. winit already hides Ctrl and Alt
//! while the real AltGr key is held, but Ctrl+Alt pressed on the left reaches us
//! as a chord (and egui drops its text). Such keys are text, never shortcuts.

use egui::Key;

/// The text `key` types with Ctrl+Alt (and Shift when `shift`) on the current
/// keyboard layout, or `None` if it types nothing there. `Some("")` is a dead key
/// (an accent that combines with the next key). `physical` is the key's position
/// (US QWERTY names), preferred over the logical `key` when known.
pub fn altgr_text(key: Key, physical: Option<Key>, shift: bool) -> Option<String> {
    let key = physical.unwrap_or(key);
    #[cfg(test)]
    {
        test_layout::altgr_text(key, shift)
    }
    #[cfg(all(windows, not(test)))]
    {
        win::altgr_text_in(win::current_layout(), key, shift)
    }
    #[cfg(all(not(windows), not(test)))]
    {
        let _ = (key, shift);
        None
    }
}

/// Set 1 scan code of the key at `key`'s position on a US keyboard.
#[cfg_attr(not(windows), allow(dead_code))]
fn scan_code(key: Key) -> Option<u32> {
    use Key::*;
    Some(match key {
        Backtick => 0x29,
        Num1 => 0x02,
        Num2 => 0x03,
        Num3 => 0x04,
        Num4 => 0x05,
        Num5 => 0x06,
        Num6 => 0x07,
        Num7 => 0x08,
        Num8 => 0x09,
        Num9 => 0x0A,
        Num0 => 0x0B,
        Minus => 0x0C,
        Equals => 0x0D,
        Q => 0x10,
        W => 0x11,
        E => 0x12,
        R => 0x13,
        T => 0x14,
        Y => 0x15,
        U => 0x16,
        I => 0x17,
        O => 0x18,
        P => 0x19,
        OpenBracket => 0x1A,
        CloseBracket => 0x1B,
        A => 0x1E,
        S => 0x1F,
        D => 0x20,
        F => 0x21,
        G => 0x22,
        H => 0x23,
        J => 0x24,
        K => 0x25,
        L => 0x26,
        Semicolon => 0x27,
        Quote => 0x28,
        Backslash => 0x2B,
        IntlBackslash => 0x56,
        Z => 0x2C,
        X => 0x2D,
        C => 0x2E,
        V => 0x2F,
        B => 0x30,
        N => 0x31,
        M => 0x32,
        Comma => 0x33,
        Period => 0x34,
        Slash => 0x35,
        Space => 0x39,
        _ => return None,
    })
}

#[cfg(windows)]
pub(crate) mod win {
    use egui::Key;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MapVirtualKeyExW, ToUnicodeEx, HKL, MAPVK_VSC_TO_VK, VK_CONTROL, VK_LCONTROL, VK_LMENU,
        VK_LSHIFT, VK_MENU, VK_SHIFT,
    };

    /// Layout of the calling (UI) thread.
    #[cfg_attr(test, allow(dead_code))]
    pub fn current_layout() -> HKL {
        unsafe { GetKeyboardLayout(0) }
    }

    /// [`super::altgr_text`] for the layout `hkl`.
    pub fn altgr_text_in(hkl: HKL, key: Key, shift: bool) -> Option<String> {
        let scan = super::scan_code(key)?;
        let vk = unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, hkl) };
        if vk == 0 {
            return None;
        }
        let mut state = [0u8; 256];
        for k in [VK_CONTROL, VK_LCONTROL, VK_MENU, VK_LMENU] {
            state[k as usize] = 0x80;
        }
        if shift {
            state[VK_SHIFT as usize] = 0x80;
            state[VK_LSHIFT as usize] = 0x80;
        }
        let mut buf = [0u16; 8];
        // Flag 4: leave the keyboard state (pending dead keys) alone (Windows 10 1607+).
        let n = unsafe { ToUnicodeEx(vk, scan, state.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, 4, hkl) };
        if n < 0 {
            return Some(String::new());
        }
        let text = String::from_utf16_lossy(&buf[..n as usize]);
        (!text.is_empty() && !text.chars().any(char::is_control)).then_some(text)
    }
}

/// A fake layout for unit tests (the machine's real layout must not matter).
#[cfg(test)]
pub mod test_layout {
    use egui::Key;
    use std::cell::Cell;

    thread_local! {
        static GERMAN: Cell<bool> = const { Cell::new(false) };
    }

    /// Run `body` with the German (QWERTZ) layout active on this thread.
    pub fn with_german<R>(body: impl FnOnce() -> R) -> R {
        GERMAN.with(|g| g.set(true));
        let result = body();
        GERMAN.with(|g| g.set(false));
        result
    }

    pub fn altgr_text(key: Key, shift: bool) -> Option<String> {
        if !GERMAN.with(Cell::get) || shift {
            return None;
        }
        german_altgr(key).map(str::to_owned)
    }

    /// AltGr characters of the German layout, by US key position.
    pub fn german_altgr(key: Key) -> Option<&'static str> {
        Some(match key {
            Key::Q => "@",
            Key::E => "€",
            Key::M => "µ",
            Key::Num2 => "²",
            Key::Num3 => "³",
            Key::Num7 => "{",
            Key::Num8 => "[",
            Key::Num9 => "]",
            Key::Num0 => "}",
            Key::Minus => "\\",
            Key::CloseBracket => "~",
            Key::IntlBackslash => "|",
            _ => return None,
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayoutList, LoadKeyboardLayoutW, UnloadKeyboardLayout, HKL, KLF_NOTELLSHELL,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn loaded_layouts() -> Vec<HKL> {
        let mut list = vec![std::ptr::null_mut(); 64];
        let n = unsafe { GetKeyboardLayoutList(list.len() as i32, list.as_mut_ptr()) };
        list.truncate(n.max(0) as usize);
        list
    }

    /// Ask Windows itself what the real layouts type: German AltGr characters
    /// are text, US has none. Loads the German layout for a moment (unloaded
    /// again unless it was already installed).
    #[test]
    #[ignore]
    fn real_layouts_report_altgr_text() {
        let before = loaded_layouts();
        let german = unsafe { LoadKeyboardLayoutW(wide("00000407").as_ptr(), KLF_NOTELLSHELL) };
        let us = unsafe { LoadKeyboardLayoutW(wide("00000409").as_ptr(), KLF_NOTELLSHELL) };
        assert!(!german.is_null() && !us.is_null());
        let results: Vec<(Key, Option<String>, Option<String>)> = test_layout_keys()
            .into_iter()
            .map(|k| (k, win::altgr_text_in(german, k, false), win::altgr_text_in(us, k, false)))
            .collect();
        for layout in [german, us] {
            if !before.contains(&layout) {
                unsafe { UnloadKeyboardLayout(layout) };
            }
        }
        for (key, de, en) in results {
            assert_eq!(de.as_deref(), test_layout::german_altgr(key), "German Ctrl+Alt+{key:?}");
            assert_eq!(en, None, "US Ctrl+Alt+{key:?}");
        }
    }

    fn test_layout_keys() -> Vec<Key> {
        vec![Key::Q, Key::E, Key::M, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num7, Key::Num0, Key::T, Key::W]
    }

    #[test]
    fn every_typing_key_has_a_scan_code() {
        for key in [Key::A, Key::Z, Key::Num0, Key::Num9, Key::Minus, Key::Slash, Key::IntlBackslash] {
            assert!(scan_code(key).is_some(), "{key:?}");
        }
        assert_eq!(scan_code(Key::F1), None);
        assert_eq!(scan_code(Key::ArrowLeft), None);
    }
}
