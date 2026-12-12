//! Windows' theme settings, read by the bubble and the tray, and the theme
//! of Tinydial's own menus.

use tracing::debug;
use windows::core::{w, PCSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};

/// « Choose your Windows mode » set to dark: the taskbar's and the system
/// flyouts' theme (not the apps' one). Light when unknown.
pub fn system_is_dark() -> bool {
    let mut value = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && value == 0
}

/// Windows' build number (19045 for Windows 10 22H2, 22000 and up for
/// Windows 11), 0 when unknown.
fn build() -> u32 {
    let mut text = [0u16; 16];
    let mut size = std::mem::size_of_val(&text) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if read.is_err() {
        return 0;
    }
    String::from_utf16_lossy(&text).trim_end_matches('\0').parse().unwrap_or(0)
}

/// Draws Tinydial's menus (the tray's) light or dark. Windows has no public API
/// for it: uxtheme's `SetPreferredAppMode` (ordinal 135, Windows 10 1903 and
/// up, the one tao already calls with « allow dark ») forces the mode, and
/// `FlushMenuThemes` (ordinal 136) applies it. Without them (older Windows),
/// the menus stay light. Returns whether the mode was set.
pub fn set_menus_dark(dark: bool) -> bool {
    const SET_PREFERRED_APP_MODE: u16 = 135;
    const FLUSH_MENU_THEMES: u16 = 136;
    const FORCE_DARK: i32 = 2;
    const FORCE_LIGHT: i32 = 3;
    if build() < 18362 {
        debug!("tray menu: Windows build {} keeps light menus", build());
        return false;
    }
    let Ok(uxtheme) = (unsafe { LoadLibraryW(w!("uxtheme.dll")) }) else { return false };
    let ordinal = |n: u16| unsafe { GetProcAddress(uxtheme, PCSTR(n as usize as *const u8)) };
    let (Some(set_mode), Some(flush)) = (ordinal(SET_PREFERRED_APP_MODE), ordinal(FLUSH_MENU_THEMES)) else {
        return false;
    };
    // SAFETY: the signatures of these two ordinals since Windows 10 1903.
    unsafe {
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
        let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
        set_mode(if dark { FORCE_DARK } else { FORCE_LIGHT });
        flush();
    }
    true
}
