//! Launch at login (SPEC §7 *Lancement au démarrage*).
//!
//! - macOS: the app's login item (`SMAppService.mainApp`), listed
//!   in System Settings → General → Login Items → « Open at Login ». Its
//!   status follows that list exactly: removing Tinydial there turns it off.
//!   Only for an app in `/Applications` or `~/Applications`: elsewhere
//!   (a translocated or dev copy), Settings ask to move it.
//! - Windows: the `Tinydial` value of `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//!   Not for a build run from Cargo's `target` folder ([`cargo_build`]): a
//!   dev build must not open at every login.
//!
//! The OS's state is the truth: at launch, `launch_at_login` in the config
//! is brought in line with it ([`reconcile`]). The key stays absent until
//! something decides: the first successful action turns launch at login on
//! ([`turn_on_after_success`]), never the first launch.

use std::path::Path;

use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use tracing::warn;

/// The config's value once the OS's state is known. Absent stays absent
/// while the OS has nothing (nothing decided yet); otherwise the OS wins.
pub fn reconcile(saved: Option<bool>, os_enabled: bool) -> Option<bool> {
    match (saved, os_enabled) {
        (None, false) => None,
        (_, os_enabled) => Some(os_enabled),
    }
}

/// Whether a successful action turns launch at login on: only while it
/// was never decided, and where it can be.
pub fn turn_on_after_success(saved: Option<bool>, available: bool) -> bool {
    saved.is_none() && available
}

/// macOS: whether the executable belongs to an app in `/Applications` or
/// `~/Applications` (`…/Tinydial.app/Contents/MacOS/tinydial`). A translocated
/// copy (Gatekeeper runs a quarantined app from a random folder) is not.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn in_applications(exe: &Path, home: Option<&Path>) -> bool {
    let in_app_bundle = exe
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(|dir| dir.parent()?.parent())
        .filter(|bundle| bundle.extension().is_some_and(|ext| ext == "app"));
    let Some(bundle) = in_app_bundle else {
        return false;
    };
    let user_apps = home.map(|home| home.join("Applications"));
    bundle.starts_with("/Applications") || user_apps.is_some_and(|dir| bundle.starts_with(dir))
}

/// Windows: whether the executable is a build in Cargo's `target` folder
/// (`…\target\debug\tinydial.exe`, `…\target\<triple>\release\tinydial.exe`),
/// not an installed copy.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn cargo_build(exe: &Path) -> bool {
    let path = exe.to_string_lossy();
    let mut parts = path.split(['/', '\\']).map(str::to_ascii_lowercase);
    parts.any(|p| p == "target") && parts.any(|p| p == "debug" || p == "release")
}

/// The OS's launch at login for Tinydial.
pub struct LoginItem {
    /// `None` where it cannot be set (macOS: outside Applications).
    launcher: Option<AutoLaunch>,
}

impl LoginItem {
    pub fn new() -> Self {
        Self { launcher: launcher() }
    }

    /// Whether Settings can turn it on and off (macOS: Tinydial is in
    /// Applications; Windows: not a Cargo build).
    pub fn available(&self) -> bool {
        self.launcher.is_some()
    }

    /// The OS's state; `None` when unavailable or unreadable.
    pub fn enabled(&self) -> Option<bool> {
        let launcher = self.launcher.as_ref()?;
        match launcher.is_enabled() {
            Ok(enabled) => Some(enabled),
            Err(e) => {
                warn!("cannot read the launch at login state: {e}");
                None
            }
        }
    }

    /// Turns it on or off in the OS.
    pub fn set(&self, enabled: bool) -> Result<(), String> {
        let Some(launcher) = self.launcher.as_ref() else {
            return Err("not available here".into());
        };
        let result = if enabled { launcher.enable() } else { launcher.disable() };
        result.map_err(|e| e.to_string())
    }
}

#[cfg(target_os = "macos")]
fn launcher() -> Option<AutoLaunch> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    if !in_applications(&exe, dirs::home_dir().as_deref()) {
        return None;
    }
    // SMAppService registers the running app: no name or path needed.
    AutoLaunchBuilder::new()
        .set_macos_launch_mode(auto_launch::MacOSLaunchMode::SMAppService)
        .build()
        .inspect_err(|e| warn!("launch at login unavailable: {e}"))
        .ok()
}

#[cfg(windows)]
fn launcher() -> Option<AutoLaunch> {
    let exe = std::env::current_exe().ok()?;
    if cargo_build(&exe) {
        return None;
    }
    // Quoted: the crate writes the path as it is, and a user's folder may
    // hold a space (`C:\Users\Jean Dupont\AppData\Local\Tinydial\tinydial.exe`).
    AutoLaunchBuilder::new()
        .set_app_name("Tinydial")
        .set_app_path(&format!("\"{}\"", exe.display()))
        .set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser)
        .build()
        .inspect_err(|e| warn!("launch at login unavailable: {e}"))
        .ok()
}

/// Other systems are out of scope (SPEC §1).
#[cfg(not(any(target_os = "macos", windows)))]
fn launcher() -> Option<AutoLaunch> {
    let _ = AutoLaunchBuilder::new;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_os_state_wins_once_something_was_decided() {
        assert_eq!(reconcile(None, false), None, "nothing decided yet");
        assert_eq!(reconcile(None, true), Some(true));
        assert_eq!(reconcile(Some(true), true), Some(true));
        assert_eq!(reconcile(Some(true), false), Some(false), "removed in System Settings");
        assert_eq!(reconcile(Some(false), true), Some(true), "added in System Settings");
        assert_eq!(reconcile(Some(false), false), Some(false));
    }

    #[test]
    fn the_first_success_turns_it_on_once() {
        assert!(turn_on_after_success(None, true));
        assert!(!turn_on_after_success(None, false), "outside Applications: later");
        assert!(!turn_on_after_success(Some(false), true), "turned off by the user");
        assert!(!turn_on_after_success(Some(true), true), "already on");
    }

    #[test]
    fn only_an_app_in_applications_can_launch_at_login() {
        let home = Path::new("/Users/me");
        let yes = |path: &str| assert!(in_applications(Path::new(path), Some(home)), "{path}");
        let no = |path: &str| assert!(!in_applications(Path::new(path), Some(home)), "{path}");
        yes("/Applications/Tinydial.app/Contents/MacOS/tinydial");
        yes("/Applications/Utilities/Tinydial.app/Contents/MacOS/tinydial");
        yes("/Users/me/Applications/Tinydial.app/Contents/MacOS/tinydial");
        no("/Users/me/Downloads/Tinydial.app/Contents/MacOS/tinydial");
        no("/private/var/folders/x/T/AppTranslocation/1234/d/Tinydial.app/Contents/MacOS/tinydial");
        no("/Users/me/dev/Tinydial/src-tauri/target/debug/tinydial");
        no("/Applications/tinydial");
        no("/Applications/Tinydial/Contents/MacOS/tinydial");
        no("/Users/other/Applications/Tinydial.app/Contents/MacOS/tinydial");
        assert!(!in_applications(Path::new("/Users/me/Applications/Tinydial.app/Contents/MacOS/tinydial"), None));
    }

    #[test]
    fn a_windows_dev_build_never_launches_at_login() {
        let dev = |path: &str| assert!(cargo_build(Path::new(path)), "{path}");
        let installed = |path: &str| assert!(!cargo_build(Path::new(path)), "{path}");
        dev(r"C:\Users\me\Tinydial\src-tauri\target\debug\tinydial.exe");
        dev(r"C:\Users\me\Tinydial\src-tauri\target\x86_64-pc-windows-msvc\release\tinydial.exe");
        dev(r"D:\Code\Tinydial\src-tauri\Target\Release\tinydial.exe");
        installed(r"C:\Users\me\AppData\Local\Programs\Tinydial\tinydial.exe");
        installed(r"C:\Program Files\Tinydial\tinydial.exe");
        installed(r"C:\Users\me\release\target\tinydial.exe");
    }
}
