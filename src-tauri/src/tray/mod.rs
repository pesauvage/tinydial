//! The tray (SPEC §6): its menu and its icon.
//!
//! The player controller publishes a [`TrayView`] (what it knows of the
//! current target, the last error, the missing permissions); this module
//! turns it into a [`MenuSpec`] and an [`IconChoice`], two pure functions
//! tested here, then draws them: AppKit on macOS ([`macos`]), Tauri's menu
//! with Segoe Fluent icons on Windows ([`windows`], its image in
//! [`windows_icon`]), Tauri's menu without icons elsewhere ([`fallback`]).
//! Everything that touches the menu runs on the main thread; [`update`] can
//! be called from any thread.
//!
//! Menu (choices of the user in D2, after the palette spike):
//! ```text
//! ⚠ Erreur : Sonos injoignable              (until the next success, SPEC §5)
//! ⚠ Autoriser le pilotage de Spotify…       (clickable, when refused)
//! ⚠ Autoriser le réseau local…              (clickable, when refused)
//! ♪ Titre                                    (the artist under it)
//!   Artiste
//! 🔈 Arc Ultra + One (Sonos) · 45 %
//!    🔈 ━━━━━━━●──────── 🔊                (volume slider, G1)
//!    Son coupé                             (check line)
//! ──────────
//! ⏮ Précédent                  ⌃⌥⌘←
//! ⏸ Pause                      ⌃⌥⌘ Espace
//! ⏭ Suivant                    ⌃⌥⌘→
//! ──────────
//! ✓ Lecture aléatoire                      (check lines, G1)
//!   Répétition
//! ──────────
//! ⚙ Réglages…                  ⌘,
//! ⇩ Mises à jour…                         (the version is in Settings, G1;
//!                                          « Installer la version x.y.z et
//!                                          relancer » once downloaded, G3)
//! ⏻ Quitter                    ⌘Q
//! ```

#[cfg(not(any(target_os = "macos", windows)))]
mod fallback;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_icon;
#[cfg(any(windows, test))]
mod windows_menu;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::AppHandle;
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
#[cfg(not(target_os = "macos"))]
use tracing::warn;

use crate::config::Platform;
use crate::messages::{self, Lang, Text};
use crate::shortcuts::{label, Action};

#[cfg(not(any(target_os = "macos", windows)))]
use fallback as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

/// « Mises à jour… » opens this page where Tinydial cannot update itself
/// yet (Windows, until milestone C).
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub const RELEASES_URL: &str = "https://github.com/pesauvage/tinydial/releases";
#[cfg(target_os = "macos")]
pub const AUTOMATION_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation";
#[cfg(target_os = "macos")]
pub const LOCAL_NETWORK_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork";
#[cfg(target_os = "macos")]
pub const ACCESSIBILITY_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

/// The header for a target: « Arc Ultra + One (Sonos) · 45 % », or
/// « Spotify · son coupé ».
pub fn header_text(name: &str, volume: Option<u8>, muted: bool) -> String {
    match volume {
        _ if muted => Text::HeaderMuted.fill(&[("player", name)]),
        Some(volume) => format!("{name} · {}", messages::percent(volume)),
        None => name.to_owned(),
    }
}

/// What the header's player line says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Header {
    /// Startup: « Recherche des lecteurs… ».
    #[default]
    Searching,
    /// Rule 8: « Aucun lecteur trouvé » or « Sonos injoignable ».
    NoTarget(&'static str),
    /// The target an action would go to, its volume when known, and
    /// whether it is muted (a Sonos group's mute, or volume 0).
    Target { name: String, volume: Option<u8>, muted: bool },
}

/// What the current target is doing, for the Play/Pause line and the
/// polling cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transport {
    /// Not read yet.
    #[default]
    Unknown,
    Playing,
    /// Paused or stopped.
    Paused,
    /// A Sonos group on its TV or line-in input: the volume works, Play/Pause,
    /// Next and Previous do not (SPEC §4 *Sonos*).
    NoControls,
}

/// The current title, for the header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: Option<String>,
}

/// Everything the tray shows, as the controller knows it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayView {
    pub header: Header,
    pub track: Option<NowPlaying>,
    pub transport: Transport,
    /// Shuffle and repeat, when known (G1).
    pub shuffle: Option<bool>,
    pub repeat: Option<bool>,
    /// Shuffle and repeat cannot be switched: a Spotify Connect group that
    /// the local app does not drive (SPEC §4).
    pub switches_locked: bool,
    /// Shuffle alone cannot: Spotify on Windows (SPEC §4).
    pub shuffle_locked: bool,
    /// The last error, until the next success (SPEC §5).
    pub error: Option<String>,
    /// The Automation permission for Spotify was refused (`-1743`).
    pub automation_denied: bool,
    /// The Sonos discovery failed as a missing Local Network permission does
    /// (a hint, not a proof: `SonosError::may_need_local_network_permission`).
    pub local_network_denied: bool,
    /// The media keys are on, but the Accessibility permission is missing
    /// (G2): they stay with the system.
    pub accessibility_missing: bool,
}

impl TrayView {
    /// The header's line, as in the log.
    pub fn header_line(&self) -> String {
        match &self.header {
            Header::Searching => Text::Searching.get().to_owned(),
            Header::NoTarget(message) => (*message).to_owned(),
            Header::Target { name, volume, muted } => header_text(name, *volume, *muted),
        }
    }
}

/// The updates line (G3, SPEC §6): what the updater is doing (macOS until
/// milestone C).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum UpdatesLine {
    /// « Mises à jour… »: a click checks now.
    #[default]
    Check,
    /// « Recherche de mises à jour… », greyed.
    Checking,
    /// « Téléchargement de la version x.y.z… », greyed.
    Downloading(String),
    /// « Installer la version x.y.z et relancer »: a click installs it.
    Install(String),
    /// « Installation… », greyed.
    Installing,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl UpdatesLine {
    pub fn title(&self) -> String {
        match self {
            UpdatesLine::Check => Text::Updates.get().to_owned(),
            UpdatesLine::Checking => Text::UpdatesChecking.get().to_owned(),
            UpdatesLine::Downloading(version) => Text::UpdatesDownloading.fill(&[("version", version)]),
            UpdatesLine::Install(version) => Text::UpdatesInstall.fill(&[("version", version)]),
            UpdatesLine::Installing => Text::UpdatesInstalling.get().to_owned(),
        }
    }

    /// Whether a click does something.
    pub fn enabled(&self) -> bool {
        matches!(self, UpdatesLine::Check | UpdatesLine::Install(_))
    }
}

/// Play/Pause line: what a click would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayPauseLine {
    /// « Lecture » (play icon): the target is paused, or its state unknown.
    Play,
    /// « Pause » (pause icon): the target plays.
    Pause,
}

/// The menu's content, line by line. Lines that are `None` or `false` are
/// hidden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuSpec {
    /// « Erreur : … », with the orange alert icon.
    pub error: Option<String>,
    /// « Autoriser le pilotage de Spotify… », clickable.
    pub allow_automation: bool,
    /// « Autoriser le réseau local… », clickable.
    pub allow_local_network: bool,
    /// « Autoriser les touches média… », clickable.
    pub allow_media_keys: bool,
    /// Title and artist (the subtitle).
    pub track: Option<NowPlaying>,
    /// The player line: « Spotify · 45 % », « Aucun lecteur trouvé »…
    pub player: String,
    /// Under the player line: « Lancez Spotify ou vérifiez le réseau Sonos ».
    pub player_hint: Option<&'static str>,
    /// The volume slider, 0–100: the target's volume, 0 when muted.
    pub volume: u8,
    /// Greyed without a target, or before its volume is known.
    pub volume_enabled: bool,
    /// « Son coupé », checked when the target is muted.
    pub muted: bool,
    pub mute_enabled: bool,
    pub previous_enabled: bool,
    pub play_pause: PlayPauseLine,
    pub play_pause_enabled: bool,
    pub next_enabled: bool,
    /// « Lecture aléatoire » and « Répétition », checked when on.
    pub shuffle: bool,
    pub shuffle_enabled: bool,
    pub repeat: bool,
    pub repeat_enabled: bool,
    /// The updates line; not from the view, the updater sets it
    /// ([`set_updates_line`]).
    pub updates: UpdatesLine,
}

/// The menu for `view` (SPEC §6, *Variantes de l'en-tête*): the commands
/// are greyed without a target; Previous, Play/Pause, Next, Shuffle and
/// Repeat also for a Sonos group on its TV or line-in input; Shuffle and
/// Repeat also when locked (Spotify Connect driven elsewhere); the slider
/// until the volume is known.
pub fn menu_spec(view: &TrayView) -> MenuSpec {
    let has_target = matches!(view.header, Header::Target { .. });
    let controls = has_target && view.transport != Transport::NoControls;
    let switches = controls && !view.switches_locked;
    let (volume, muted) = match view.header {
        Header::Target { volume, muted, .. } => (volume, muted),
        _ => (None, false),
    };
    MenuSpec {
        error: view.error.as_ref().map(|e| Text::ErrorLine.fill(&[("message", e)])),
        allow_automation: view.automation_denied,
        allow_local_network: view.local_network_denied,
        allow_media_keys: view.accessibility_missing,
        track: if has_target { view.track.clone() } else { None },
        player: view.header_line(),
        player_hint: (view.header == Header::NoTarget(Text::NoPlayer.get())).then_some(Text::NoPlayerHint.get()),
        volume: if muted { 0 } else { volume.unwrap_or(0).min(100) },
        volume_enabled: has_target && (volume.is_some() || muted),
        muted,
        mute_enabled: has_target,
        previous_enabled: controls,
        play_pause: if view.transport == Transport::Playing { PlayPauseLine::Pause } else { PlayPauseLine::Play },
        play_pause_enabled: controls,
        next_enabled: controls,
        shuffle: switches && !view.shuffle_locked && view.shuffle == Some(true),
        shuffle_enabled: switches && !view.shuffle_locked,
        repeat: switches && view.repeat == Some(true),
        repeat_enabled: switches,
        updates: UpdatesLine::default(),
    }
}

/// The check lines whose state on screen, `shown` (« Son coupé », « Lecture
/// aléatoire », « Répétition »), differs from `spec`: each line's name and
/// the state it should have. Only Tinydial sets them, yet the menu once
/// showed « Son coupé » checked without a target, its state unchanged since
/// (07/12/2026): every refresh compares and sets them back (SPEC §6).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn drifted_checks(spec: &MenuSpec, shown: [bool; 3]) -> Vec<(&'static str, bool)> {
    [("mute", spec.muted), ("shuffle", spec.shuffle), ("repeat", spec.repeat)]
        .into_iter()
        .zip(shown)
        .filter(|((_, wanted), on)| wanted != on)
        .map(|(line, _)| line)
        .collect()
}

/// Which tray image to show (SPEC §6 *Icône*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconChoice {
    /// The volume in notches of 10 % (0 to 10), or `None` for the fixed
    /// knob: no target, or its volume not known yet.
    pub step: Option<u8>,
    /// The orange warning replaces the knob: nothing to control, or a
    /// failed action while the OSD is off (SPEC §5 *Quand l'OSD est
    /// désactivé*, §6 *Icône*).
    pub warning: bool,
}

/// The image for `view` (SPEC §6 *Icône*). Muted: the 0 % image. The
/// warning: nothing to control (« Sonos injoignable », « Aucun lecteur
/// trouvé »), the OSD on or off; or the error line of a failed action while
/// the OSD is off (`osd_enabled`: the OSD shows the errors itself). A
/// player to control shows no warning for the Sonos that do not answer:
/// background failures leave no error line (choice of the user, 07/12/2026).
pub fn icon_choice(view: &TrayView, osd_enabled: bool) -> IconChoice {
    let step = match view.header {
        Header::Target { muted: true, .. } => Some(0),
        Header::Target { volume: Some(volume), .. } => Some(volume_step(volume)),
        _ => None,
    };
    let nothing_to_control = matches!(view.header, Header::NoTarget(_));
    IconChoice { step, warning: nothing_to_control || (view.error.is_some() && !osd_enabled) }
}

/// The notch of a volume: the nearest one, except that 0 and 10 are kept for
/// a volume of exactly 0 % and 100 %: at 3 % something still plays.
pub fn volume_step(volume: u8) -> u8 {
    match volume {
        0 => 0,
        100.. => 10,
        v => (v.saturating_add(5) / 10).clamp(1, 9),
    }
}

/// What the menu asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum TrayEvent {
    /// The menu is opening: refresh what it shows (SPEC §6).
    Opened,
    /// Previous, Play/Pause, Next, Mute, Shuffle or Repeat, as if its
    /// shortcut were pressed.
    Command(Action),
    /// The volume slider moved to this value.
    Volume(u8),
    AllowAutomation,
    AllowLocalNetwork,
    AllowMediaKeys,
    Settings,
    Updates,
    Quit,
}

/// A shortcut as a menu shows it next to its command: the key and the
/// modifiers, in the platform's terms.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct KeyEquivalent {
    /// macOS `keyEquivalent`: the character, or the private-use character of
    /// a function key (`NSLeftArrowFunctionKey`…).
    pub key: String,
    pub control: bool,
    pub option: bool,
    pub command: bool,
    pub shift: bool,
}

/// The menu's key equivalent for a shortcut, if the key has one. `layout`
/// gives what the keyboard layout prints on a letter or punctuation key
/// (`shortcuts::label::layout_char`): the key stored as `KeyQ` shows « A »
/// on an AZERTY keyboard, as in Settings.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn key_equivalent(shortcut: &Shortcut, layout: impl Fn(Code) -> Option<String>) -> Option<KeyEquivalent> {
    let key = match layout(shortcut.key).filter(|c| !c.trim().is_empty()) {
        // Lowercase: an uppercase key equivalent would add Shift.
        Some(printed) => printed.to_lowercase(),
        None => us_key_equivalent(shortcut.key)?,
    };
    let mods = shortcut.mods;
    Some(KeyEquivalent {
        key,
        control: mods.contains(Modifiers::CONTROL),
        option: mods.contains(Modifiers::ALT),
        command: mods.contains(Modifiers::SUPER),
        shift: mods.contains(Modifiers::SHIFT),
    })
}

/// The key equivalent of `code` on a US keyboard.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn us_key_equivalent(code: Code) -> Option<String> {
    Some(match code {
        Code::ArrowUp => "\u{F700}".to_owned(),
        Code::ArrowDown => "\u{F701}".to_owned(),
        Code::ArrowLeft => "\u{F702}".to_owned(),
        Code::ArrowRight => "\u{F703}".to_owned(),
        Code::Space => " ".to_owned(),
        Code::Enter => "\r".to_owned(),
        Code::Tab => "\t".to_owned(),
        Code::Escape => "\u{1b}".to_owned(),
        Code::Backspace => "\u{8}".to_owned(),
        Code::Delete => "\u{F728}".to_owned(),
        Code::Home => "\u{F729}".to_owned(),
        Code::End => "\u{F72B}".to_owned(),
        Code::PageUp => "\u{F72C}".to_owned(),
        Code::PageDown => "\u{F72D}".to_owned(),
        Code::Comma => ",".to_owned(),
        Code::Period => ".".to_owned(),
        Code::Slash => "/".to_owned(),
        Code::Semicolon => ";".to_owned(),
        Code::Quote => "'".to_owned(),
        Code::BracketLeft => "[".to_owned(),
        Code::BracketRight => "]".to_owned(),
        Code::Backslash => "\\".to_owned(),
        Code::Minus => "-".to_owned(),
        Code::Equal => "=".to_owned(),
        Code::Backquote => "`".to_owned(),
        code => {
            let name = code.to_string();
            if let Some(letter) = name.strip_prefix("Key").filter(|l| l.len() == 1) {
                letter.to_ascii_lowercase()
            } else if let Some(digit) = name.strip_prefix("Digit").filter(|d| d.len() == 1) {
                digit.to_owned()
            } else if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=35).contains(n)) {
                // NSF1FunctionKey is U+F704.
                char::from_u32(0xF704 + n - 1)?.to_string()
            } else {
                return None;
            }
        }
    })
}

/// A shortcut as the Windows menu writes it after its command, in the
/// app's language: « Ctrl+Alt+Maj+→ » (choice of the user, C), the
/// modifiers in Windows' order (Win, Ctrl, Alt, Maj), the key as Settings
/// write it (`shortcuts::label`: the keyboard layout's letter, the names of
/// the text table).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn shortcut_text(shortcut: &Shortcut) -> String {
    shortcut_text_in(shortcut, messages::lang(), label::layout_char)
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn shortcut_text_in(shortcut: &Shortcut, lang: Lang, layout: impl Fn(Code) -> Option<String>) -> String {
    let modifiers = [
        (Modifiers::SUPER, "Win"),
        (Modifiers::CONTROL, "Ctrl"),
        (Modifiers::ALT, "Alt"),
        (Modifiers::SHIFT, Text::SettingsKeyShift.in_lang(lang)),
    ];
    let mut parts: Vec<String> = modifiers
        .into_iter()
        .filter(|(flag, _)| shortcut.mods.contains(*flag))
        .map(|(_, name)| name.to_owned())
        .collect();
    parts.push(label::key_label(shortcut.key, Platform::Windows, lang, layout));
    parts.join("+")
}

/// Installs the menu on the tray icon; call once, on the main thread, from
/// the app's setup. `on_event` runs on the main thread and must return at
/// once.
pub fn install(
    tray: &tauri::tray::TrayIcon,
    on_event: impl Fn(TrayEvent) + Send + 'static,
) -> tauri::Result<()> {
    platform::install(tray, Box::new(on_event))
}

/// Set by the `--tray-remote` dev tool: the controller's views are ignored.
static REMOTE: AtomicBool = AtomicBool::new(false);

/// What the tray should show now. The main thread always applies the latest
/// one: an update queued behind a newer one shows nothing older.
static LATEST: Mutex<Option<(MenuSpec, IconChoice)>> = Mutex::new(None);

/// Counts the refreshes asked for by an opening menu that came back
/// ([`menu_refreshed`]); the menu waits for the next one ([`wait_for_refresh`]).
static REFRESHED: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

/// How long an opening menu waits for its refresh (typically ~100 ms: the
/// players, then the target's state). Past it, the menu opens with the last
/// state known and changes when the refresh comes back.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
pub const MENU_WAIT: Duration = Duration::from_millis(200);

/// The refresh asked for by an opening menu came back, and the view is
/// published. From any thread.
pub fn menu_refreshed() {
    let (count, wake) = &REFRESHED;
    *count.lock().unwrap_or_else(PoisonError::into_inner) += 1;
    wake.notify_all();
}

/// The number of refreshes so far, to wait for the next one.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn refresh_count() -> u64 {
    *REFRESHED.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Waits until the count passes `since`, at most `timeout`. Returns whether
/// it did.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn wait_for_refresh(since: u64, timeout: Duration) -> bool {
    let (count, wake) = &REFRESHED;
    let deadline = Instant::now() + timeout;
    let mut count = count.lock().unwrap_or_else(PoisonError::into_inner);
    while *count <= since {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        count = wake.wait_timeout(count, left).unwrap_or_else(PoisonError::into_inner).0;
    }
    true
}

/// The updates line, set by the updater from its own thread.
static UPDATES_LINE: Mutex<UpdatesLine> = Mutex::new(UpdatesLine::Check);

/// The latest view, with the current updates line.
fn latest() -> Option<(MenuSpec, IconChoice)> {
    let mut latest = LATEST.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some((spec, _)) = latest.as_mut() {
        spec.updates = UPDATES_LINE.lock().unwrap_or_else(PoisonError::into_inner).clone();
    }
    latest
}

/// Shows `line` as the menu's updates line (G3). From any thread.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn set_updates_line(app: &AppHandle, line: UpdatesLine) {
    *UPDATES_LINE.lock().unwrap_or_else(PoisonError::into_inner) = line;
    on_main(app, apply_latest);
}

/// Shows `view` in the menu and the icon. From any thread.
pub fn update(app: &AppHandle, view: &TrayView, osd_enabled: bool) {
    if !REMOTE.load(Ordering::Relaxed) {
        show(app, view, osd_enabled);
    }
}

/// Dev tool (`--tray-remote`): from now on, only [`remote_show`] changes
/// the tray.
#[cfg(any(target_os = "macos", windows))]
pub fn remote_start() {
    REMOTE.store(true, Ordering::Relaxed);
}

/// Dev tool: shows `view` whatever the controller knows.
#[cfg(any(target_os = "macos", windows))]
pub fn remote_show(app: &AppHandle, view: &TrayView, osd_enabled: bool) {
    show(app, view, osd_enabled);
}

/// Dev tool: opens the menu for `seconds`, as a click does.
#[cfg(target_os = "macos")]
pub fn remote_open_menu(app: &AppHandle, seconds: f64, report: std::path::PathBuf) {
    let _ = app.run_on_main_thread(move || macos::open_menu(seconds, report));
}

/// Dev tool: switches a check line (`mute`, `shuffle`, `repeat`) on screen
/// only, as the menu once did by itself, for [`drifted_checks`].
#[cfg(target_os = "macos")]
pub fn remote_drift(line: String) {
    dispatch2::DispatchQueue::main().exec_async(move || macos::drift(&line));
}

/// Dev tool: writes where the icon is, without opening the menu.
#[cfg(target_os = "macos")]
pub fn remote_locate_icon(report: std::path::PathBuf) {
    dispatch2::DispatchQueue::main().exec_async(move || macos::locate_icon(report));
}

/// Dev tool: writes where the icon is (`icon X Y W H`, physical pixels of
/// the virtual screen).
#[cfg(windows)]
pub fn remote_locate_icon(app: &AppHandle, report: std::path::PathBuf) {
    let handle = app.clone();
    on_main(app, move || windows::locate_icon(&handle, report));
}

fn show(app: &AppHandle, view: &TrayView, osd_enabled: bool) {
    *LATEST.lock().unwrap_or_else(PoisonError::into_inner) = Some((menu_spec(view), icon_choice(view, osd_enabled)));
    on_main(app, apply_latest);
}

/// Shows the latest view. On the main thread.
fn apply_latest() {
    if let Some((spec, icon)) = latest() {
        platform::apply(spec, icon);
    }
}

/// Shows the shortcuts of the menu's commands next to them (only the
/// registered ones). From any thread.
pub fn set_shortcuts(app: &AppHandle, shortcuts: Vec<(Action, Shortcut)>) {
    on_main(app, move || platform::set_shortcuts(shortcuts));
}

/// Runs `change` on the main thread, without waiting. macOS: on the main
/// dispatch queue, which runs while the menu is open (event tracking mode),
/// so that the menu changes under the eyes when its reads come back; Tauri's
/// main-thread events wait for the menu to close.
fn on_main(app: &AppHandle, change: impl FnOnce() + Send + 'static) {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        dispatch2::DispatchQueue::main().exec_async(change);
    }
    #[cfg(not(target_os = "macos"))]
    if let Err(e) = app.run_on_main_thread(change) {
        warn!("cannot update the tray: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(volume: Option<u8>) -> Header {
        Header::Target { name: "Arc Ultra + One (Sonos)".into(), volume, muted: false }
    }

    fn playing() -> TrayView {
        TrayView {
            header: target(Some(45)),
            track: Some(NowPlaying { title: "Les Nuits de juillet".into(), artist: Some("Camille Arden".into()) }),
            transport: Transport::Playing,
            ..TrayView::default()
        }
    }

    #[test]
    fn header_text_format() {
        assert_eq!(header_text("Arc Ultra + One (Sonos)", Some(45), false), "Arc Ultra + One (Sonos) · 45\u{202F}%");
        assert_eq!(header_text("Spotify", Some(30), false), "Spotify · 30\u{202F}%");
        assert_eq!(header_text("Spotify", None, false), "Spotify");
        assert_eq!(header_text("Spotify", Some(0), true), "Spotify · son coupé");
        assert_eq!(header_text("Arc (Sonos)", Some(45), true), "Arc (Sonos) · son coupé");
    }

    #[test]
    fn a_playing_target_has_its_title_and_every_command() {
        let spec = menu_spec(&playing());
        assert_eq!(spec.player, "Arc Ultra + One (Sonos) · 45\u{202F}%");
        assert_eq!(spec.player_hint, None);
        assert_eq!(spec.track.as_ref().map(|t| t.title.as_str()), Some("Les Nuits de juillet"));
        assert_eq!(spec.play_pause, PlayPauseLine::Pause);
        assert!(spec.previous_enabled && spec.play_pause_enabled && spec.next_enabled);
        assert_eq!((spec.volume, spec.volume_enabled), (45, true));
        assert!(!spec.muted && spec.mute_enabled);
        assert!(!spec.shuffle && spec.shuffle_enabled && !spec.repeat && spec.repeat_enabled, "unknown: unchecked");
        assert_eq!(spec.error, None);
        assert!(!spec.allow_automation && !spec.allow_local_network && !spec.allow_media_keys);
    }

    #[test]
    fn a_paused_or_unread_target_offers_play() {
        for transport in [Transport::Paused, Transport::Unknown] {
            let spec = menu_spec(&TrayView { transport, ..playing() });
            assert_eq!(spec.play_pause, PlayPauseLine::Play, "{transport:?}");
            assert!(spec.play_pause_enabled);
        }
    }

    #[test]
    fn the_tv_input_greys_the_commands() {
        let view = TrayView { transport: Transport::NoControls, track: None, shuffle: Some(true), ..playing() };
        let spec = menu_spec(&view);
        assert!(!spec.previous_enabled && !spec.play_pause_enabled && !spec.next_enabled);
        assert!(!spec.shuffle_enabled && !spec.repeat_enabled && !spec.shuffle);
        assert!(spec.volume_enabled && spec.mute_enabled, "the volume works on the TV input");
        assert_eq!(spec.player, "Arc Ultra + One (Sonos) · 45\u{202F}%");
    }

    #[test]
    fn locked_switches_grey_shuffle_and_repeat_only() {
        let view = TrayView { shuffle: Some(true), repeat: Some(true), switches_locked: true, ..playing() };
        let spec = menu_spec(&view);
        assert!(!spec.shuffle_enabled && !spec.repeat_enabled && !spec.shuffle && !spec.repeat);
        assert!(
            spec.previous_enabled && spec.play_pause_enabled && spec.next_enabled,
            "Spotify Connect takes the transport commands"
        );
        assert!(spec.volume_enabled && spec.mute_enabled);
    }

    #[test]
    fn a_locked_shuffle_greys_shuffle_alone() {
        let view = TrayView { shuffle: Some(true), repeat: Some(true), shuffle_locked: true, ..playing() };
        let spec = menu_spec(&view);
        assert!(!spec.shuffle_enabled && !spec.shuffle);
        assert!(spec.repeat_enabled && spec.repeat);
    }

    #[test]
    fn checks_that_drifted_from_the_menu_are_found() {
        let unreachable = menu_spec(&TrayView { header: Header::NoTarget(Text::SonosUnreachable.get()), ..playing() });
        assert_eq!(drifted_checks(&unreachable, [true, false, false]), [("mute", false)], "the case seen on 07/12");
        assert!(drifted_checks(&unreachable, [false; 3]).is_empty());

        let view = TrayView { shuffle: Some(true), repeat: Some(false), ..playing() };
        assert_eq!(drifted_checks(&menu_spec(&view), [false, false, true]), [("shuffle", true), ("repeat", false)]);
    }

    #[test]
    fn startup_and_no_player_grey_the_commands() {
        let searching = menu_spec(&TrayView::default());
        assert_eq!(searching.player, Text::Searching.get());
        assert_eq!(searching.player_hint, None);
        assert!(!searching.previous_enabled && !searching.play_pause_enabled && !searching.next_enabled);
        assert!(!searching.volume_enabled && !searching.mute_enabled);
        assert!(!searching.shuffle_enabled && !searching.repeat_enabled);

        let none = menu_spec(&TrayView { header: Header::NoTarget(Text::NoPlayer.get()), ..playing() });
        assert_eq!(none.player, "Aucun lecteur trouvé");
        assert_eq!(none.player_hint, Some(Text::NoPlayerHint.get()));
        assert_eq!(none.track, None, "no title without a target");
        assert!(!none.previous_enabled && !none.play_pause_enabled && !none.next_enabled);

        let lost = menu_spec(&TrayView { header: Header::NoTarget(Text::SonosUnreachable.get()), ..TrayView::default() });
        assert_eq!(lost.player, "Sonos injoignable");
        assert_eq!(lost.player_hint, None);
    }

    #[test]
    fn mute_shuffle_and_repeat_lines() {
        let muted = TrayView {
            header: Header::Target { name: "Spotify".into(), volume: Some(0), muted: true },
            shuffle: Some(true),
            repeat: Some(false),
            ..playing()
        };
        let spec = menu_spec(&muted);
        assert_eq!(spec.player, "Spotify · son coupé");
        assert_eq!((spec.volume, spec.volume_enabled, spec.muted), (0, true, true));
        assert!(spec.shuffle && !spec.repeat);

        // A muted Sonos group keeps its volume: the slider shows 0.
        let sonos = TrayView { header: Header::Target { name: "Arc (Sonos)".into(), volume: Some(45), muted: true }, ..playing() };
        assert_eq!(menu_spec(&sonos).volume, 0);
        assert_eq!(icon_choice(&sonos, true).step, Some(0), "muted: the 0 % image");

        // Volume not read yet: the slider waits.
        let unknown = TrayView { header: target(None), ..playing() };
        let spec = menu_spec(&unknown);
        assert!(!spec.volume_enabled && spec.mute_enabled);
    }

    #[test]
    fn errors_and_permissions_come_above_the_header() {
        let view = TrayView {
            error: Some("Spotify ne répond pas".into()),
            automation_denied: true,
            local_network_denied: true,
            accessibility_missing: true,
            ..playing()
        };
        let spec = menu_spec(&view);
        assert_eq!(spec.error.as_deref(), Some("Erreur : Spotify ne répond pas"));
        assert!(spec.allow_automation && spec.allow_local_network && spec.allow_media_keys);
        assert!(spec.next_enabled, "a permission line does not grey the commands");
    }

    #[test]
    fn volume_steps_keep_0_and_100_for_exact_values() {
        let cases = [
            (0, 0),
            (1, 1),
            (4, 1),
            (5, 1),
            (14, 1),
            (15, 2),
            (44, 4),
            (45, 5),
            (55, 6),
            (94, 9),
            (95, 9),
            (99, 9),
            (100, 10),
            (120, 10),
        ];
        for (volume, step) in cases {
            assert_eq!(volume_step(volume), step, "{volume} %");
        }
    }

    #[test]
    fn the_icon_follows_the_target_volume() {
        assert_eq!(icon_choice(&playing(), true), IconChoice { step: Some(5), warning: false });
        let unknown = TrayView { header: target(None), ..playing() };
        assert_eq!(icon_choice(&unknown, true).step, None, "volume not read yet: fixed knob");
        assert_eq!(icon_choice(&TrayView::default(), true).step, None);
        let none = TrayView { header: Header::NoTarget(Text::NoPlayer.get()), ..TrayView::default() };
        assert_eq!(icon_choice(&none, true).step, None);
    }

    #[test]
    fn a_failed_action_shows_the_warning_only_when_the_osd_is_off() {
        let failed = TrayView { error: Some("Sonos injoignable".into()), ..playing() };
        assert_eq!(icon_choice(&failed, true), IconChoice { step: Some(5), warning: false });
        assert_eq!(icon_choice(&failed, false), IconChoice { step: Some(5), warning: true });
        assert!(!icon_choice(&playing(), false).warning);
    }

    #[test]
    fn nothing_to_control_shows_the_warning_the_osd_on_or_off() {
        for message in [Text::SonosUnreachable.get(), Text::NoPlayer.get()] {
            let none = TrayView { header: Header::NoTarget(message), ..TrayView::default() };
            for osd in [true, false] {
                assert_eq!(icon_choice(&none, osd), IconChoice { step: None, warning: true }, "{message}, OSD {osd}");
            }
        }
        // Spotify to control while the Sonos do not answer: no warning.
        let spotify = TrayView { header: Header::Target { name: "Spotify".into(), volume: Some(38), muted: false }, ..playing() };
        assert!(!icon_choice(&spotify, false).warning && !icon_choice(&spotify, true).warning);
        assert!(!icon_choice(&TrayView::default(), false).warning, "startup: searching, no warning");
    }

    #[test]
    fn key_equivalents_of_the_default_shortcuts() {
        let hyper = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER;
        let key = |code| key_equivalent(&Shortcut::new(Some(hyper), code), no_layout).map(|k| k.key);
        assert_eq!(key(Code::ArrowLeft).as_deref(), Some("\u{F702}"));
        assert_eq!(key(Code::ArrowRight).as_deref(), Some("\u{F703}"));
        assert_eq!(key(Code::Space).as_deref(), Some(" "));
        let k = key_equivalent(&Shortcut::new(Some(hyper), Code::Space), no_layout).unwrap();
        assert!(k.control && k.option && k.command && !k.shift);
    }

    #[test]
    fn windows_shortcut_texts() {
        let text = |mods, code| shortcut_text_in(&Shortcut::new(Some(mods), code), Lang::Fr, no_layout);
        let hyper = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(text(hyper, Code::ArrowRight), "Ctrl+Alt+Maj+→");
        assert_eq!(text(hyper, Code::ArrowLeft), "Ctrl+Alt+Maj+←");
        assert_eq!(text(hyper, Code::Space), "Ctrl+Alt+Maj+Espace");
        assert_eq!(text(Modifiers::SUPER | Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyP), "Win+Ctrl+Maj+P");
        assert_eq!(text(Modifiers::CONTROL, Code::Digit7), "Ctrl+7");
        assert_eq!(text(Modifiers::CONTROL, Code::F13), "Ctrl+F13");
        assert_eq!(text(Modifiers::CONTROL, Code::Comma), "Ctrl+,");
        assert_eq!(text(Modifiers::CONTROL, Code::NumpadAdd), "Ctrl+Pavé num. +");
        assert_eq!(text(Modifiers::CONTROL, Code::Home), "Ctrl+Origine");
        assert_eq!(text(Modifiers::CONTROL, Code::PageDown), "Ctrl+Pg suiv");
        // In English, the names of the Settings (D3).
        let english = |mods, code| shortcut_text_in(&Shortcut::new(Some(mods), code), Lang::En, no_layout);
        assert_eq!(english(hyper, Code::ArrowRight), "Ctrl+Alt+Shift+→");
        assert_eq!(english(hyper, Code::Space), "Ctrl+Alt+Shift+Space");
        assert_eq!(english(Modifiers::SUPER | Modifiers::SHIFT, Code::KeyP), "Win+Shift+P");
        assert_eq!(english(Modifiers::CONTROL, Code::PageDown), "Ctrl+Page Down");
        assert_eq!(english(Modifiers::ALT, Code::Escape), "Alt+Esc");
        // The keyboard layout's letter, as in Settings: AZERTY's key at QWERTY's Q.
        let azerty = |code| (code == Code::KeyQ).then(|| "a".to_owned());
        assert_eq!(shortcut_text_in(&Shortcut::new(Some(hyper), Code::KeyQ), Lang::Fr, azerty), "Ctrl+Alt+Maj+A");
    }

    #[test]
    fn key_equivalents_of_letters_digits_and_function_keys() {
        let key = |mods, code| key_equivalent(&Shortcut::new(Some(mods), code), no_layout);
        let a = key(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyA).unwrap();
        assert_eq!((a.key.as_str(), a.shift, a.control), ("a", true, true));
        assert_eq!(key(Modifiers::CONTROL, Code::Digit7).unwrap().key, "7");
        assert_eq!(key(Modifiers::CONTROL, Code::F1).unwrap().key, "\u{F704}");
        assert_eq!(key(Modifiers::CONTROL, Code::F13).unwrap().key, "\u{F710}");
        assert_eq!(key(Modifiers::CONTROL, Code::NumpadAdd), None);
    }

    fn no_layout(_: Code) -> Option<String> {
        None
    }

    #[test]
    fn key_equivalents_follow_the_keyboard_layout() {
        // AZERTY: the key stored as KeyQ prints « a », Semicolon prints « m ».
        let azerty = |code| match code {
            Code::KeyQ => Some("a".to_owned()),
            Code::Semicolon => Some("M".to_owned()),
            Code::ArrowUp => Some(" ".to_owned()),
            _ => None,
        };
        let key = |code| key_equivalent(&Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), code), azerty).unwrap();
        let q = key(Code::KeyQ);
        assert_eq!((q.key.as_str(), q.shift), ("a", false));
        assert_eq!(key(Code::Semicolon).key, "m");
        assert_eq!(key(Code::KeyW).key, "w");
        assert_eq!(key(Code::ArrowUp).key, "\u{F700}");
    }
}
