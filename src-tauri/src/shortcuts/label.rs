//! How Settings show a shortcut (SPEC §7 *Raccourcis*): its modifiers and
//! the label of its key, in the platform's terms. The webview draws them:
//! `⌃⌥⌘↑` on macOS, `Ctrl + Alt + Maj + ↑` on Windows.
//!
//! The key is stored by its physical position (`KeyboardEvent.code`), so a
//! letter is labelled with what the user's layout prints on that key: the
//! key of `KeyA` reads « Q » on an AZERTY keyboard (macOS: the current
//! keyboard layout, `UCKeyTranslate`; Windows: the layout of the window in
//! front, `ToUnicodeEx`). Without a layout (tests, another thread on macOS),
//! the US label.
//!
//! Windows registers a shortcut by virtual key, which the layout places on
//! a key: [`os_shortcut`] gives the virtual key of the physical key stored.

use serde::Serialize;
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

use crate::config::Platform;
use crate::messages::{Lang, Text};

/// A shortcut for the webview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Keys {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Cmd on macOS, Win on Windows.
    pub meta: bool,
    /// The key's label: `↑`, `Espace`, `A`, `F13`…
    pub key: String,
}

impl Keys {
    pub fn of(shortcut: &Shortcut, platform: Platform, lang: Lang) -> Self {
        let mods = shortcut.mods;
        Self {
            ctrl: mods.contains(Modifiers::CONTROL),
            alt: mods.contains(Modifiers::ALT),
            shift: mods.contains(Modifiers::SHIFT),
            meta: mods.contains(Modifiers::SUPER),
            key: key_label(shortcut.key, platform, lang, layout_char),
        }
    }
}

/// The label of `code`. `layout` gives what the keyboard layout prints on
/// a letter or punctuation key, if it can tell.
pub fn key_label(code: Code, platform: Platform, lang: Lang, layout: impl Fn(Code) -> Option<String>) -> String {
    let named = |text: Text| text.in_lang(lang).to_owned();
    let symbol = match code {
        Code::ArrowUp => Some("↑"),
        Code::ArrowDown => Some("↓"),
        Code::ArrowLeft => Some("←"),
        Code::ArrowRight => Some("→"),
        _ => None,
    };
    if let Some(symbol) = symbol {
        return symbol.to_owned();
    }
    if code == Code::Space {
        return named(Text::SettingsKeySpace);
    }
    let special = match platform {
        Platform::MacOs => match code {
            Code::Enter | Code::NumpadEnter => Some("↩".to_owned()),
            Code::Tab => Some("⇥".to_owned()),
            Code::Backspace => Some("⌫".to_owned()),
            Code::Delete => Some("⌦".to_owned()),
            Code::Escape => Some("⎋".to_owned()),
            Code::Home => Some("↖".to_owned()),
            Code::End => Some("↘".to_owned()),
            Code::PageUp => Some("⇞".to_owned()),
            Code::PageDown => Some("⇟".to_owned()),
            _ => None,
        },
        Platform::Windows => match code {
            Code::Enter | Code::NumpadEnter => Some(named(Text::SettingsKeyEnter)),
            Code::Tab => Some("Tab".to_owned()),
            Code::Backspace => Some(named(Text::SettingsKeyBackspace)),
            Code::Delete => Some(named(Text::SettingsKeyDelete)),
            Code::Insert => Some(named(Text::SettingsKeyInsert)),
            Code::Escape => Some(named(Text::SettingsKeyEscape)),
            Code::Home => Some(named(Text::SettingsKeyHome)),
            Code::End => Some(named(Text::SettingsKeyEnd)),
            Code::PageUp => Some(named(Text::SettingsKeyPageUp)),
            Code::PageDown => Some(named(Text::SettingsKeyPageDown)),
            _ => None,
        },
    };
    if let Some(special) = special {
        return special;
    }
    let name = code.to_string();
    if let Some(digit) = name.strip_prefix("Digit") {
        return digit.to_owned();
    }
    if let Some(key) = name.strip_prefix("Numpad") {
        let key = match key {
            "Add" => "+",
            "Subtract" => "−",
            "Multiply" => "×",
            "Divide" => "÷",
            "Decimal" => ".",
            "Equal" => "=",
            other => other,
        };
        return format!("{} {key}", named(Text::SettingsKeyNumpad));
    }
    if let Some(printed) = layout(code).filter(|c| !c.trim().is_empty()) {
        return printed.to_uppercase();
    }
    if let Some(letter) = name.strip_prefix("Key").filter(|l| l.len() == 1) {
        return letter.to_owned();
    }
    let us = match code {
        Code::Comma => ",",
        Code::Period => ".",
        Code::Slash => "/",
        Code::Semicolon => ";",
        Code::Quote => "'",
        Code::BracketLeft => "[",
        Code::BracketRight => "]",
        Code::Backslash => "\\",
        Code::Minus => "-",
        Code::Equal => "=",
        Code::Backquote => "`",
        Code::IntlBackslash => "§",
        _ => return name,
    };
    us.to_owned()
}

/// macOS: what the current keyboard layout prints on a letter or
/// punctuation key (no modifier), on the main thread only (the Text Input
/// Sources API wants it). The tray menu uses it too, so both show the
/// same letter.
#[cfg(target_os = "macos")]
pub fn layout_char(code: Code) -> Option<String> {
    let virtual_key = mac_virtual_key(code)?;
    objc2::MainThreadMarker::new()?;
    layout::translate(virtual_key)
}

/// Windows: what the current keyboard layout prints on a letter or
/// punctuation key (no modifier). From any thread: the layout is the one of
/// the window in front (Tinydial's own while Settings or the menu are open).
#[cfg(windows)]
pub fn layout_char(code: Code) -> Option<String> {
    windows_layout::printed(scan_code(code)?)
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn layout_char(_code: Code) -> Option<String> {
    None
}

/// The shortcut to register with the OS for `shortcut`, whose key is a
/// physical key (SPEC §7). Windows' `RegisterHotKey` takes a virtual key,
/// which the layout places: `tauri-plugin-global-shortcut` turns `KeyA`
/// into `VK_A`, which AZERTY puts on the key at QWERTY's Q. So the key
/// stored is replaced by the code of the virtual key that it gives on the
/// current layout (AZERTY: `KeyQ` → `KeyA`). `None` when that virtual key
/// has no code (AZERTY's « ! », `VK_OEM_8`): the shortcut cannot be
/// registered. macOS registers physical keys: unchanged.
#[cfg(windows)]
pub fn os_shortcut(shortcut: &Shortcut) -> Option<Shortcut> {
    let Some(virtual_key) = scan_code(shortcut.key).and_then(windows_layout::virtual_key) else {
        return Some(*shortcut);
    };
    Some(Shortcut::new(Some(shortcut.mods), code_of_virtual_key(virtual_key)?))
}

#[cfg(not(windows))]
pub fn os_shortcut(shortcut: &Shortcut) -> Option<Shortcut> {
    Some(*shortcut)
}

/// The scan code (set 1, as Windows gives it) of a key whose printed
/// character depends on the layout: the same keys as [`mac_virtual_key`].
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn scan_code(code: Code) -> Option<u32> {
    Some(match code {
        Code::Backquote => 0x29,
        Code::Minus => 0x0C,
        Code::Equal => 0x0D,
        Code::KeyQ => 0x10,
        Code::KeyW => 0x11,
        Code::KeyE => 0x12,
        Code::KeyR => 0x13,
        Code::KeyT => 0x14,
        Code::KeyY => 0x15,
        Code::KeyU => 0x16,
        Code::KeyI => 0x17,
        Code::KeyO => 0x18,
        Code::KeyP => 0x19,
        Code::BracketLeft => 0x1A,
        Code::BracketRight => 0x1B,
        Code::KeyA => 0x1E,
        Code::KeyS => 0x1F,
        Code::KeyD => 0x20,
        Code::KeyF => 0x21,
        Code::KeyG => 0x22,
        Code::KeyH => 0x23,
        Code::KeyJ => 0x24,
        Code::KeyK => 0x25,
        Code::KeyL => 0x26,
        Code::Semicolon => 0x27,
        Code::Quote => 0x28,
        Code::Backslash => 0x2B,
        Code::KeyZ => 0x2C,
        Code::KeyX => 0x2D,
        Code::KeyC => 0x2E,
        Code::KeyV => 0x2F,
        Code::KeyB => 0x30,
        Code::KeyN => 0x31,
        Code::KeyM => 0x32,
        Code::Comma => 0x33,
        Code::Period => 0x34,
        Code::Slash => 0x35,
        Code::IntlBackslash => 0x56,
        _ => return None,
    })
}

/// The code that `tauri-plugin-global-shortcut` registers as the Windows
/// virtual key `virtual_key` (the reverse of its table): letters, digits
/// and the `VK_OEM_…` keys it knows.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn code_of_virtual_key(virtual_key: u16) -> Option<Code> {
    Some(match virtual_key {
        0x30..=0x39 => format!("Digit{}", char::from(virtual_key as u8)).parse().ok()?,
        0x41..=0x5A => format!("Key{}", char::from(virtual_key as u8)).parse().ok()?,
        0xBA => Code::Semicolon,
        0xBB => Code::Equal,
        0xBC => Code::Comma,
        0xBD => Code::Minus,
        0xBE => Code::Period,
        0xBF => Code::Slash,
        0xC0 => Code::Backquote,
        0xDB => Code::BracketLeft,
        0xDC => Code::Backslash,
        0xDD => Code::BracketRight,
        0xDE => Code::Quote,
        _ => return None,
    })
}

/// The macOS virtual key code (`kVK_ANSI_…`, Events.h) of a key whose
/// printed character depends on the layout. Digits keep their number.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_virtual_key(code: Code) -> Option<u16> {
    Some(match code {
        Code::KeyA => 0x00,
        Code::KeyS => 0x01,
        Code::KeyD => 0x02,
        Code::KeyF => 0x03,
        Code::KeyH => 0x04,
        Code::KeyG => 0x05,
        Code::KeyZ => 0x06,
        Code::KeyX => 0x07,
        Code::KeyC => 0x08,
        Code::KeyV => 0x09,
        Code::IntlBackslash => 0x0A,
        Code::KeyB => 0x0B,
        Code::KeyQ => 0x0C,
        Code::KeyW => 0x0D,
        Code::KeyE => 0x0E,
        Code::KeyR => 0x0F,
        Code::KeyY => 0x10,
        Code::KeyT => 0x11,
        Code::Equal => 0x18,
        Code::Minus => 0x1B,
        Code::BracketRight => 0x1E,
        Code::KeyO => 0x1F,
        Code::KeyU => 0x20,
        Code::BracketLeft => 0x21,
        Code::KeyI => 0x22,
        Code::KeyP => 0x23,
        Code::KeyL => 0x25,
        Code::KeyJ => 0x26,
        Code::Quote => 0x27,
        Code::KeyK => 0x28,
        Code::Semicolon => 0x29,
        Code::Backslash => 0x2A,
        Code::Comma => 0x2B,
        Code::Slash => 0x2C,
        Code::KeyN => 0x2D,
        Code::KeyM => 0x2E,
        Code::Period => 0x2F,
        Code::Backquote => 0x32,
        _ => return None,
    })
}

#[cfg(target_os = "macos")]
mod layout {
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn TISCopyCurrentKeyboardLayoutInputSource() -> CFTypeRef;
        fn TISGetInputSourceProperty(source: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        static kTISPropertyUnicodeKeyLayoutData: CFTypeRef;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: *const c_void,
            virtual_key_code: u16,
            key_action: u16,
            modifier_key_state: u32,
            keyboard_type: u32,
            key_translate_options: u32,
            dead_key_state: *mut u32,
            max_string_length: usize,
            actual_string_length: *mut usize,
            unicode_string: *mut u16,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
        fn CFRelease(object: CFTypeRef);
    }

    /// `kUCKeyActionDisplay`, `kUCKeyTranslateNoDeadKeysBit`.
    const KEY_ACTION_DISPLAY: u16 = 3;
    const NO_DEAD_KEYS: u32 = 1;

    /// The character the current layout gives for `virtual_key` without
    /// modifiers, as the keyboard prints it.
    pub fn translate(virtual_key: u16) -> Option<String> {
        // SAFETY: Text Input Sources calls on the main thread (checked by the
        // caller); the copied source is released, and the layout data it
        // owns is only read while it lives.
        unsafe {
            let source = TISCopyCurrentKeyboardLayoutInputSource();
            if source.is_null() {
                return None;
            }
            let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
            let result = if data.is_null() {
                None
            } else {
                let layout = CFDataGetBytePtr(data).cast::<c_void>();
                let mut dead_keys = 0u32;
                let mut length = 0usize;
                let mut chars = [0u16; 4];
                let status = UCKeyTranslate(
                    layout,
                    virtual_key,
                    KEY_ACTION_DISPLAY,
                    0,
                    u32::from(LMGetKbdType()),
                    NO_DEAD_KEYS,
                    &mut dead_keys,
                    chars.len(),
                    &mut length,
                    chars.as_mut_ptr(),
                );
                (status == 0 && length > 0).then(|| String::from_utf16_lossy(&chars[..length]))
            };
            CFRelease(source);
            result
        }
    }
}

#[cfg(windows)]
mod windows_layout {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, MapVirtualKeyExW, ToUnicodeEx, HKL, MAPVK_VSC_TO_VK};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    /// The layout of the window in front: Windows keeps one per thread, and
    /// only a thread that gets the keyboard follows the user's changes.
    /// Without a window in front, the calling thread's.
    fn current() -> HKL {
        // SAFETY: plain reads; a null window gives thread 0, the caller's.
        unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None)) }
    }

    /// The virtual key of the key at `scan` on the current layout.
    pub fn virtual_key(scan: u32) -> Option<u16> {
        // SAFETY: a plain translation, no state.
        let virtual_key = unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, Some(current())) };
        u16::try_from(virtual_key).ok().filter(|&vk| vk != 0)
    }

    /// What the current layout prints on the key at `scan`, without
    /// modifiers. A dead key (AZERTY's « ^ ») gives its spacing character.
    pub fn printed(scan: u32) -> Option<String> {
        /// Leaves the keyboard state alone (Windows 10 1607 and up): no dead
        /// key is kept for the next key the user types.
        const KEEP_STATE: u32 = 1 << 2;
        let layout = current();
        // SAFETY: plain translations; the buffers are sized by the slices.
        unsafe {
            let virtual_key = MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, Some(layout));
            if virtual_key == 0 {
                return None;
            }
            let state = [0u8; 256];
            let mut chars = [0u16; 8];
            let length = match ToUnicodeEx(virtual_key, scan, &state, &mut chars, KEEP_STATE, Some(layout)) {
                -1 => 1,
                n => usize::try_from(n).ok().filter(|&n| n > 0)?,
            };
            Some(String::from_utf16_lossy(&chars[..length.min(chars.len())]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: Platform = Platform::MacOs;
    const WIN: Platform = Platform::Windows;

    fn us(code: Code, platform: Platform, lang: Lang) -> String {
        key_label(code, platform, lang, |_| None)
    }

    #[test]
    fn arrows_and_space_on_both_systems() {
        for platform in [MAC, WIN] {
            assert_eq!(us(Code::ArrowUp, platform, Lang::Fr), "↑");
            assert_eq!(us(Code::ArrowLeft, platform, Lang::En), "←");
            assert_eq!(us(Code::Space, platform, Lang::Fr), "Espace");
            assert_eq!(us(Code::Space, platform, Lang::En), "Space");
        }
    }

    #[test]
    fn macos_draws_symbols_windows_writes_names() {
        assert_eq!(us(Code::Enter, MAC, Lang::Fr), "↩");
        assert_eq!(us(Code::Escape, MAC, Lang::En), "⎋");
        assert_eq!(us(Code::PageDown, MAC, Lang::Fr), "⇟");
        assert_eq!(us(Code::Enter, WIN, Lang::Fr), "Entrée");
        assert_eq!(us(Code::Enter, WIN, Lang::En), "Enter");
        assert_eq!(us(Code::Escape, WIN, Lang::Fr), "Échap");
        assert_eq!(us(Code::Delete, WIN, Lang::Fr), "Suppr");
    }

    #[test]
    fn letters_digits_and_function_keys() {
        assert_eq!(us(Code::KeyA, MAC, Lang::Fr), "A");
        assert_eq!(us(Code::Digit7, WIN, Lang::En), "7");
        assert_eq!(us(Code::F13, MAC, Lang::Fr), "F13");
        assert_eq!(us(Code::Semicolon, WIN, Lang::En), ";");
        assert_eq!(us(Code::Numpad5, MAC, Lang::En), "Keypad 5");
        assert_eq!(us(Code::NumpadAdd, WIN, Lang::Fr), "Pavé num. +");
    }

    #[test]
    fn the_layout_names_letters_and_punctuation() {
        // AZERTY: the key at QWERTY's A prints « a »… at QWERTY's Q.
        let azerty = |code| match code {
            Code::KeyQ => Some("a".to_owned()),
            Code::Semicolon => Some("m".to_owned()),
            Code::Digit1 => Some("&".to_owned()),
            _ => None,
        };
        assert_eq!(key_label(Code::KeyQ, MAC, Lang::Fr, azerty), "A");
        assert_eq!(key_label(Code::Semicolon, MAC, Lang::Fr, azerty), "M");
        assert_eq!(key_label(Code::Digit1, MAC, Lang::Fr, azerty), "1", "digits keep their number");
        assert_eq!(key_label(Code::KeyZ, MAC, Lang::Fr, azerty), "Z", "US label without the layout");
        assert_eq!(key_label(Code::KeyA, MAC, Lang::Fr, |_| Some(" ".into())), "A", "a blank is no label");
    }

    #[test]
    fn every_layout_key_has_a_virtual_code() {
        for code in [Code::KeyA, Code::KeyQ, Code::KeyZ, Code::KeyM, Code::Semicolon, Code::Comma, Code::IntlBackslash] {
            assert!(mac_virtual_key(code).is_some(), "{code:?}");
        }
        assert_eq!(mac_virtual_key(Code::Digit1), None);
        assert_eq!(mac_virtual_key(Code::ArrowUp), None);
    }

    #[test]
    fn windows_knows_the_same_layout_keys() {
        for code in [Code::KeyA, Code::KeyQ, Code::KeyZ, Code::KeyM, Code::Semicolon, Code::Comma, Code::IntlBackslash, Code::Backquote] {
            assert_eq!(scan_code(code).is_some(), mac_virtual_key(code).is_some(), "{code:?}");
        }
        assert_eq!(scan_code(Code::KeyQ), Some(0x10));
        assert_eq!(scan_code(Code::KeyA), Some(0x1E));
        assert_eq!(scan_code(Code::Digit1), None);
        assert_eq!(scan_code(Code::ArrowUp), None);
    }

    #[test]
    fn virtual_keys_go_back_to_the_plugin_codes() {
        // AZERTY: the key at QWERTY's Q gives VK_A, registered as KeyA.
        assert_eq!(code_of_virtual_key(0x41), Some(Code::KeyA));
        assert_eq!(code_of_virtual_key(0x5A), Some(Code::KeyZ));
        assert_eq!(code_of_virtual_key(0x31), Some(Code::Digit1));
        assert_eq!(code_of_virtual_key(0xBA), Some(Code::Semicolon));
        assert_eq!(code_of_virtual_key(0xDE), Some(Code::Quote));
        // VK_OEM_8 (AZERTY's « ! ») and VK_OEM_102 have no code in the plugin.
        assert_eq!(code_of_virtual_key(0xDF), None);
        assert_eq!(code_of_virtual_key(0xE2), None);
    }

    #[test]
    fn other_systems_register_the_physical_key() {
        let shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyQ);
        #[cfg(not(windows))]
        assert_eq!(os_shortcut(&shortcut), Some(shortcut));
        #[cfg(windows)]
        assert_eq!(os_shortcut(&shortcut).map(|s| s.mods), Some(shortcut.mods));
    }
}
