//! The Settings window (SPEC §7): one webview (`src/index.html`), created
//! when it opens and destroyed when it closes, in the app's process
//! (decision of D3: no separate process).
//!
//! Rust owns everything: the webview shows a [`View`] and sends changes
//! through the commands below; each change is applied and saved at once.
//! The webview's texts come from `messages.rs` (command `texts`).
//!
//! - Players: the local Spotify app ([`platform::spotify_app`]) and the
//!   Sonos as the player controller sees them ([`sonos_changed`], event
//!   `sonos`).
//! - Shortcuts: a capture suspends every shortcut ([`ShortcutManager::suspend`]),
//!   the combination is checked ([`shortcuts::check_capture`]), saved, and
//!   all shortcuts registered again; an OS refusal puts the old one back.
//! - General: volume step, bubble (with its preview, [`osd::preview`]),
//!   launch at login ([`crate::autostart`]), reset and quit (SPEC §8).
//!
//! Dev variables, for screenshots: `TINYDIAL_SETTINGS_THEME=light|dark` forces
//! the window's appearance (the system's stays), `TINYDIAL_SETTINGS_VARIANT=windows`
//! shows the Windows layout on a Mac, `TINYDIAL_SETTINGS_TAB=players|api|shortcuts|general`
//! picks the first tab.

mod platform;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{
    App, AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tracing::{debug, error, info, warn};

use crate::autostart::{self, LoginItem};
use crate::config::{self, Config, ConfigStore, Platform};
use crate::media_keys::{self, MediaKeys, Permission};
use crate::messages::{self, Lang, Text};
use crate::player::{Player, SettingsChange, SonosView};
use crate::shortcuts::label::Keys;
use crate::shortcuts::{self, Action, ActionStatus, CaptureError, Captured, ShortcutError, ShortcutManager, Status};
use crate::{osd, tray};

pub const LABEL: &str = "settings";
/// Width of the window, in points: the macOS layout (tabs in the toolbar)
/// and the Windows one (navigation pane on the left, SPEC §7).
const MAC_WIDTH: f64 = 600.0;
const WINDOWS_WIDTH: f64 = 760.0;
/// The page sets the height to its content's, as macOS settings windows
/// do for each tab; until then, this.
const FIRST_HEIGHT: f64 = 480.0;
/// The window shows when the page is drawn, or after this anyway.
const SHOW_FALLBACK: Duration = Duration::from_millis(1500);

/// The window's look: each system's, or Windows' on a Mac for screenshots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Variant {
    Macos,
    Windows,
}

/// What Settings keep while the app runs.
pub struct SettingsState {
    login: LoginItem,
    /// A shortcut capture is running: every shortcut is unregistered.
    capturing: AtomicBool,
    /// The first successful action was seen (launch at login, SPEC §7).
    first_success_seen: AtomicBool,
    sonos: Mutex<SonosView>,
    /// The last tab shown, to open on it again (memory only).
    tab: Mutex<Option<String>>,
    /// Set by the dev remote (`--settings-remote`): overrides the variable.
    variant: Mutex<Option<Variant>>,
}

impl SettingsState {
    fn sonos(&self) -> MutexGuard<'_, SonosView> {
        self.sonos.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Sets up Settings at launch: brings `launch_at_login` in line with the
/// OS (SPEC §7, the OS's state is the truth).
pub fn init(app: &App) {
    let login = LoginItem::new();
    let store = app.state::<ConfigStore>();
    let config = store.get();
    match login.enabled() {
        Some(os) => {
            let saved = config.launch_at_login;
            let reconciled = autostart::reconcile(saved, os);
            if reconciled != saved {
                info!("launch at login: {saved:?} in the config, {os} in the OS; config set to {reconciled:?}");
                if let Err(e) = store.update(|c| c.launch_at_login = reconciled) {
                    error!("cannot save the config: {e}");
                }
            } else {
                info!("launch at login: {os}");
            }
        }
        None if login.available() => {}
        None => info!("launch at login: unavailable here (not an installed copy: a cargo build, or outside Applications on macOS)"),
    }
    app.manage(SettingsState {
        login,
        capturing: AtomicBool::new(false),
        first_success_seen: AtomicBool::new(false),
        sonos: Mutex::new(SonosView { enabled: config.sonos_enabled, ..SonosView::default() }),
        tab: Mutex::new(std::env::var("TINYDIAL_SETTINGS_TAB").ok()),
        variant: Mutex::new(None),
    });
}

// --- What the webview shows ------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    /// The rules (Cmd or Ctrl on macOS…): `macos` or `windows`.
    platform: &'static str,
    variant: Variant,
    tab: Option<String>,
    version: String,
    accent: Option<platform::Accent>,
    volume_step: u8,
    bubble: Bubble,
    shortcuts: Vec<ShortcutView>,
    shortcuts_are_default: bool,
    capturing: bool,
    launch: Launch,
    /// The daily check for updates (G3).
    update_check: bool,
    /// Where an invalid `config.toml` was moved at launch (SPEC §7).
    backup_path: Option<String>,
    limits: Limits,
    /// The keyboard's media keys (G2); `None` on Windows until milestone C.
    media_keys: Option<MediaKeysView>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MediaKeysView {
    enabled: bool,
    permission: Permission,
    /// macOS 27+: System Settings call the list « Device Control and Data
    /// Access », not « Accessibility ».
    device_control: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Bubble {
    enabled: bool,
    show_player: bool,
    width: u16,
    scroll_speed: u16,
    /// « Valeurs par défaut » shows under the group otherwise.
    is_default: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Launch {
    /// macOS: Tinydial is in Applications.
    available: bool,
    enabled: bool,
    /// Not decided yet: it turns on after the first successful action.
    undecided: bool,
}

/// Bounds and steps of the controls: `[min, max, step]`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    volume_step: [u16; 3],
    width: [u16; 3],
    scroll_speed: [u16; 3],
}

const LIMITS: Limits = Limits {
    volume_step: [config::VOLUME_STEP_MIN as u16, config::VOLUME_STEP_MAX as u16, 1],
    width: [config::OSD_WIDTH_MIN, config::OSD_WIDTH_MAX, 20],
    scroll_speed: [config::OSD_SCROLL_SPEED_MIN, config::OSD_SCROLL_SPEED_MAX, 5],
};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ShortcutView {
    /// The config key: `volume_up`…
    action: &'static str,
    /// `None` when there is no shortcut (cleared, or invalid in the file).
    keys: Option<Keys>,
    /// Why it does not work, in the app's language.
    problem: Option<String>,
}

/// The players as Settings → Players shows them.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayersView {
    spotify: platform::SpotifyApp,
    sonos: SonosView,
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOs => "macos",
        Platform::Windows => "windows",
    }
}

fn os_name(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOs => "macOS",
        Platform::Windows => "Windows",
    }
}

fn variant(app: &AppHandle) -> Variant {
    let forced = *app.state::<SettingsState>().variant.lock().unwrap_or_else(PoisonError::into_inner);
    forced.unwrap_or_else(|| match (Platform::CURRENT, std::env::var("TINYDIAL_SETTINGS_VARIANT").as_deref()) {
        (_, Ok("windows")) | (Platform::Windows, _) => Variant::Windows,
        _ => Variant::Macos,
    })
}

/// The name of an action, as the Shortcuts tab writes it.
pub fn action_name(action: Action) -> Text {
    match action {
        Action::VolumeUp => Text::SettingsVolumeUp,
        Action::VolumeDown => Text::SettingsVolumeDown,
        Action::PlayPause => Text::SettingsPlayPause,
        Action::NextTrack => Text::Next,
        Action::PrevTrack => Text::Previous,
        Action::Mute => Text::SettingsMute,
        Action::Shuffle => Text::Shuffle,
        Action::Repeat => Text::Repeat,
    }
}

/// The bubble's settings are the defaults (no « Valeurs par défaut » link).
fn bubble_is_default(config: &Config) -> bool {
    let defaults = Config::default();
    config.osd_enabled == defaults.osd_enabled
        && config.osd_show_player == defaults.osd_show_player
        && config.osd_width == defaults.osd_width
        && config.osd_scroll_speed == defaults.osd_scroll_speed
}

/// Why a shortcut of the config does not work, in `lang`.
fn status_problem(status: &Status, platform: Platform, lang: Lang) -> Option<String> {
    let fill = |text: Text, values: &[(&str, &str)]| messages::fill(text.in_lang(lang), values);
    match status {
        Status::Registered | Status::Unset => None,
        Status::Invalid(ShortcutError::OptionOnly) => Some(Text::SettingsShortcutOptionOnly.in_lang(lang).into()),
        Status::Invalid(_) => Some(Text::SettingsShortcutInvalid.in_lang(lang).into()),
        Status::Conflict(other) => Some(fill(Text::SettingsShortcutTaken, &[("action", action_name(*other).in_lang(lang))])),
        Status::Refused(_) => Some(fill(Text::SettingsShortcutRefused, &[("os", os_name(platform))])),
    }
}

/// Why a typed combination is refused, in `lang`.
fn capture_problem(error: &CaptureError, lang: Lang) -> String {
    let text = match error {
        CaptureError::Invalid(ShortcutError::OptionOnly) => Text::SettingsShortcutOptionOnly,
        CaptureError::Invalid(ShortcutError::MediaKey(_)) if Platform::CURRENT == Platform::Windows => {
            Text::SettingsShortcutMediaKeyWindows
        }
        CaptureError::Invalid(ShortcutError::MediaKey(_)) => Text::SettingsShortcutMediaKey,
        CaptureError::Invalid(_) => Text::SettingsShortcutUnknownKey,
        CaptureError::NeedsModifier => Text::SettingsShortcutNeedsModifier,
        CaptureError::Taken(other) => {
            return messages::fill(Text::SettingsShortcutTaken.in_lang(lang), &[("action", action_name(*other).in_lang(lang))]);
        }
    };
    text.in_lang(lang).into()
}

/// The Shortcuts tab: each action's keys and problem. Without statuses
/// (the shortcuts could not start), the config's text alone.
fn shortcut_views(config: &config::Shortcuts, statuses: &[ActionStatus], platform: Platform, lang: Lang) -> Vec<ShortcutView> {
    Action::ALL
        .into_iter()
        .map(|action| {
            let text = action.shortcut_text(config);
            let status = statuses.iter().find(|s| s.action == action && s.text == text).map(|s| &s.status);
            ShortcutView {
                action: action.config_key(),
                keys: shortcuts::parse(text, platform).ok().flatten().map(|s| Keys::of(&s, platform, lang)),
                problem: status.and_then(|s| status_problem(s, platform, lang)),
            }
        })
        .collect()
}

fn view(app: &AppHandle) -> View {
    let state = app.state::<SettingsState>();
    let config = app.state::<ConfigStore>().get();
    let statuses = app.try_state::<ShortcutManager>().map(|m| m.statuses()).unwrap_or_default();
    let platform = Platform::CURRENT;
    let lang = messages::lang();
    let tab = state.tab.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let launch_enabled = match state.login.enabled() {
        Some(enabled) => enabled,
        None => config.launch_at_login == Some(true) && state.login.available(),
    };
    View {
        platform: platform_name(platform),
        variant: variant(app),
        tab,
        version: app.package_info().version.to_string(),
        accent: platform::accent(),
        volume_step: config.volume_step,
        bubble: Bubble {
            enabled: config.osd_enabled,
            show_player: config.osd_show_player,
            width: config.osd_width,
            scroll_speed: config.osd_scroll_speed,
            is_default: bubble_is_default(&config),
        },
        shortcuts: shortcut_views(&config.shortcuts, &statuses, platform, lang),
        shortcuts_are_default: config.shortcuts == config::Shortcuts::defaults_for(platform),
        capturing: state.capturing.load(Ordering::SeqCst),
        launch: Launch {
            available: state.login.available(),
            enabled: launch_enabled,
            undecided: config.launch_at_login.is_none(),
        },
        update_check: config.update_check,
        backup_path: app.state::<ConfigStore>().backup_path().map(|p| p.display().to_string()),
        limits: LIMITS,
        media_keys: (platform == Platform::MacOs).then(|| MediaKeysView {
            enabled: config.media_keys,
            permission: app.try_state::<MediaKeys>().map_or(Permission::Missing, |keys| keys.permission()),
            device_control: media_keys::device_control_list(),
        }),
    }
}

// --- Changes ---------------------------------------------------------------

/// A change of the General or Players tab, as the webview sends it:
/// `{ key: "osdWidth", value: 300 }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "key", content = "value", rename_all = "camelCase")]
pub enum Change {
    VolumeStep(i64),
    OsdEnabled(bool),
    OsdShowPlayer(bool),
    OsdWidth(i64),
    OsdScrollSpeed(i64),
    /// The bubble group's « Valeurs par défaut ».
    BubbleDefaults,
    SonosEnabled(bool),
    MediaKeys(bool),
    UpdateCheck(bool),
}

/// Applies `change` to `config` (bounds are kept by the store).
pub fn apply(config: &mut Config, change: Change) {
    let defaults = Config::default();
    match change {
        Change::VolumeStep(step) => config.volume_step = config::clamp_volume_step(step),
        Change::OsdEnabled(on) => config.osd_enabled = on,
        Change::OsdShowPlayer(on) => config.osd_show_player = on,
        Change::OsdWidth(width) => config.osd_width = config::clamp_osd_width(width),
        Change::OsdScrollSpeed(speed) => config.osd_scroll_speed = config::clamp_osd_scroll_speed(speed),
        Change::BubbleDefaults => {
            config.osd_enabled = defaults.osd_enabled;
            config.osd_show_player = defaults.osd_show_player;
            config.osd_width = defaults.osd_width;
            config.osd_scroll_speed = defaults.osd_scroll_speed;
        }
        Change::SonosEnabled(on) => config.sonos_enabled = on,
        Change::MediaKeys(on) => config.media_keys = on,
        Change::UpdateCheck(on) => config.update_check = on,
    }
}

/// What the player controller must know of a saved change.
fn controller_change(change: Change, config: &Config) -> Option<SettingsChange> {
    match change {
        Change::VolumeStep(_) => Some(SettingsChange::VolumeStep(config.volume_step)),
        Change::SonosEnabled(on) => Some(SettingsChange::Sonos(on)),
        Change::OsdEnabled(_) | Change::BubbleDefaults => Some(SettingsChange::Republish),
        // The updater reads the config at each daily check.
        Change::OsdShowPlayer(_)
        | Change::OsdWidth(_)
        | Change::OsdScrollSpeed(_)
        | Change::MediaKeys(_)
        | Change::UpdateCheck(_) => None,
    }
}

fn tell_player(app: &AppHandle, change: SettingsChange) {
    match app.try_state::<Player>() {
        Some(player) => player.settings(change),
        None => warn!("no player controller, {change:?} not applied until the next launch"),
    }
}

/// Registers the config's shortcuts again and shows them in the tray menu.
pub fn register_shortcuts(app: &AppHandle) -> Vec<ActionStatus> {
    let Some(manager) = app.try_state::<ShortcutManager>() else {
        return Vec::new();
    };
    let config = app.state::<ConfigStore>().get();
    let statuses = manager.register(app, &config.shortcuts);
    let registered = statuses
        .iter()
        .filter(|s| s.status == Status::Registered)
        .filter_map(|s| Some((s.action, shortcuts::parse(&s.text, Platform::CURRENT).ok()??)))
        .collect();
    tray::set_shortcuts(app, registered);
    statuses
}

fn save(app: &AppHandle, change: impl FnOnce(&mut Config)) {
    if let Err(e) = app.state::<ConfigStore>().update(change) {
        error!("cannot save the config: {e}");
    }
}

/// Ends a capture: the shortcuts come back.
fn end_capture(app: &AppHandle) {
    if app.state::<SettingsState>().capturing.swap(false, Ordering::SeqCst) {
        register_shortcuts(app);
    }
}

// --- Commands ----------------------------------------------------------------

/// Also when the window comes back to the front: the Accessibility
/// permission may have changed meanwhile.
#[tauri::command]
pub fn settings_state(app: AppHandle) -> View {
    if let Some(keys) = app.try_state::<MediaKeys>() {
        keys.check();
    }
    view(&app)
}

#[tauri::command]
pub fn settings_set(app: AppHandle, change: Change) -> View {
    save(&app, |config| apply(config, change));
    let config = app.state::<ConfigStore>().get();
    info!("settings: {change:?} saved");
    if let Change::SonosEnabled(on) = change {
        app.state::<SettingsState>().sonos().enabled = on;
    }
    if let Change::MediaKeys(on) = change {
        if let Some(keys) = app.try_state::<MediaKeys>() {
            keys.set_enabled(on);
        }
    }
    if let Some(change) = controller_change(change, &config) {
        tell_player(&app, change);
    }
    view(&app)
}

/// The webview shows this text under the switch when it fails.
#[tauri::command]
pub fn settings_launch_at_login(app: AppHandle, enabled: bool) -> Result<View, String> {
    let state = app.state::<SettingsState>();
    if let Err(e) = state.login.set(enabled) {
        warn!("cannot turn launch at login {}: {e}", if enabled { "on" } else { "off" });
        return Err(Text::SettingsLaunchFailed.get().into());
    }
    let now = state.login.enabled().unwrap_or(enabled);
    info!("launch at login turned {} from Settings", if now { "on" } else { "off" });
    save(&app, |config| config.launch_at_login = Some(now));
    Ok(view(&app))
}

#[tauri::command]
pub fn settings_preview(app: AppHandle, width: u16, speed: u16) {
    osd::preview(&app, width, speed);
}

/// `active`: a field waits for a combination; every shortcut is
/// unregistered until it ends (SPEC §7).
#[tauri::command]
pub fn settings_capture(app: AppHandle, active: bool) {
    if active {
        let state = app.state::<SettingsState>();
        if !state.capturing.swap(true, Ordering::SeqCst) {
            if let Some(manager) = app.try_state::<ShortcutManager>() {
                manager.suspend(&app);
            }
        }
    } else {
        end_capture(&app);
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureResult {
    view: View,
    /// Why the combination was not kept.
    error: Option<String>,
}

/// A combination typed for `action`: checked, saved and registered with
/// every other shortcut, which ends the capture. Refused by the OS, the
/// previous shortcut comes back.
#[tauri::command]
pub fn settings_set_shortcut(app: AppHandle, action: String, captured: Captured) -> Result<CaptureResult, String> {
    let action = Action::from_config_key(&action).ok_or_else(|| format!("unknown action {action}"))?;
    let platform = Platform::CURRENT;
    let lang = messages::lang();
    let text = shortcuts::captured_text(&captured, platform);
    let before = app.state::<ConfigStore>().get().shortcuts;
    let error = match shortcuts::check_capture(&before, action, &text, platform) {
        Err(e) => {
            info!("shortcut {action} = \"{text}\" not kept: {e:?}");
            end_capture(&app);
            Some(capture_problem(&e, lang))
        }
        Ok(_) => {
            save(&app, |config| action.set_shortcut_text(&mut config.shortcuts, text.clone()));
            app.state::<SettingsState>().capturing.store(false, Ordering::SeqCst);
            let statuses = register_shortcuts(&app);
            match statuses.iter().find(|s| s.action == action).map(|s| &s.status) {
                Some(Status::Refused(reason)) => {
                    warn!("shortcut {action} = \"{text}\" refused by the OS ({reason}), previous one put back");
                    let previous = action.shortcut_text(&before).to_owned();
                    save(&app, |config| action.set_shortcut_text(&mut config.shortcuts, previous));
                    register_shortcuts(&app);
                    status_problem(&Status::Refused(reason.clone()), platform, lang)
                }
                _ => {
                    info!("shortcut {action} set to \"{text}\" from Settings");
                    None
                }
            }
        }
    };
    Ok(CaptureResult { view: view(&app), error })
}

#[tauri::command]
pub fn settings_clear_shortcut(app: AppHandle, action: String) -> Result<View, String> {
    let action = Action::from_config_key(&action).ok_or_else(|| format!("unknown action {action}"))?;
    save(&app, |config| action.set_shortcut_text(&mut config.shortcuts, String::new()));
    info!("shortcut {action} cleared from Settings");
    app.state::<SettingsState>().capturing.store(false, Ordering::SeqCst);
    register_shortcuts(&app);
    Ok(view(&app))
}

#[tauri::command]
pub fn settings_default_shortcuts(app: AppHandle) -> View {
    save(&app, |config| config.shortcuts = config::Shortcuts::defaults_for(Platform::CURRENT));
    info!("shortcuts reset to the defaults from Settings");
    app.state::<SettingsState>().capturing.store(false, Ordering::SeqCst);
    register_shortcuts(&app);
    view(&app)
}

/// Off the main thread: reading the Automation permission asks `tccd`.
#[tauri::command]
pub async fn settings_players(app: AppHandle) -> PlayersView {
    let sonos = app.state::<SettingsState>().sonos().clone();
    PlayersView { spotify: platform::spotify_app(), sonos }
}

#[tauri::command]
pub fn settings_rescan(app: AppHandle) {
    tell_player(&app, SettingsChange::Rescan);
}

/// `log`, `automation`, `localNetwork` or `accessibility` (System
/// Settings' pages).
#[tauri::command]
pub fn settings_open(app: AppHandle, what: String) {
    let data_dir = app.state::<ConfigStore>().dir().to_owned();
    match what.as_str() {
        "log" => crate::open_with_default_app(crate::logging::log_path(&data_dir).into()),
        #[cfg(target_os = "macos")]
        "automation" => crate::open_with_default_app(tray::AUTOMATION_SETTINGS_URL.into()),
        #[cfg(target_os = "macos")]
        "localNetwork" => crate::open_with_default_app(tray::LOCAL_NETWORK_SETTINGS_URL.into()),
        "accessibility" => {
            if let Some(keys) = app.try_state::<MediaKeys>() {
                keys.request();
            }
        }
        other => warn!("settings: nothing to open for {other:?}"),
    }
}

/// « Réinitialiser et quitter » (SPEC §8): launch at login off, the API
/// mode's token and the config deleted, then quit. The log stays.
#[tauri::command]
pub fn settings_reset_and_quit(app: AppHandle) {
    info!("reset and quit from Settings");
    let state = app.state::<SettingsState>();
    if state.login.available() {
        if let Err(e) = state.login.set(false) {
            warn!("cannot turn launch at login off: {e}");
        }
    }
    let data_dir = app.state::<ConfigStore>().dir().to_owned();
    for name in [config::CONFIG_FILE, "token.json"] {
        match std::fs::remove_file(data_dir.join(name)) {
            Ok(()) => info!("{name} deleted"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warn!("cannot delete {name}: {e}"),
        }
    }
    app.exit(0);
}

/// The page is drawn at `height` points: size the window to it, centre it
/// and show it.
#[tauri::command]
pub fn settings_show(app: AppHandle, height: f64) {
    resize(&app, height, true);
    show_window(&app);
}

/// Each tab sets the window's height to its content.
#[tauri::command]
pub fn settings_resize(app: AppHandle, height: f64) {
    resize(&app, height, false);
}

#[tauri::command]
pub fn settings_tab(app: AppHandle, tab: String) {
    *app.state::<SettingsState>().tab.lock().unwrap_or_else(PoisonError::into_inner) = Some(tab);
}

/// Gives the window `height` points of content. It moves first when it
/// must ([`place`]): the system would cut a window that leaves the screen.
fn resize(app: &AppHandle, height: f64, center: bool) {
    let Some(window) = app.get_webview_window(LABEL) else { return };
    let width = match variant(app) {
        Variant::Macos => MAC_WIDTH,
        Variant::Windows => WINDOWS_WIDTH,
    };
    let height = height.clamp(200.0, 900.0).ceil();
    debug!("settings window: {width} × {height} pt");
    if let Some((x, y)) = placement(&window, width, height, center) {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    if let Err(e) = window.set_size(LogicalSize::new(width, height)) {
        warn!("cannot size the settings window: {e}");
    }
}

/// [`place`] with the window's frame and its screen's work area, in pixels.
fn placement(window: &WebviewWindow, width: f64, height: f64, center: bool) -> Option<(i32, i32)> {
    let monitor = window.current_monitor().ok()??;
    let scale = window.scale_factor().ok()?;
    let (outer, inner) = (window.outer_size().ok()?, window.inner_size().ok()?);
    let position = window.outer_position().ok()?;
    let frame = |content: f64, outer: u32, inner: u32| (content * scale).round() as i32 + outer.saturating_sub(inner) as i32;
    let size = (frame(width, outer.width, inner.width), frame(height, outer.height, inner.height));
    let area = monitor.work_area();
    let area = (area.position.x, area.position.y, area.size.width as i32, area.size.height as i32);
    place((position.x, position.y), size, area, center)
}

/// Where a window of `size` goes in the work `area` (`x, y, width,
/// height`): centred when it opens, else where it is (its top stays, as
/// macOS settings windows do), raised if its bottom would leave the area.
/// `None`: it stays.
fn place(position: (i32, i32), size: (i32, i32), area: (i32, i32, i32, i32), center: bool) -> Option<(i32, i32)> {
    let (ax, ay, aw, ah) = area;
    if center {
        return Some((ax + (aw - size.0).max(0) / 2, ay + (ah - size.1).max(0) / 2));
    }
    let overflow = position.1 + size.1 - (ay + ah);
    (overflow > 0).then(|| (position.0, (position.1 - overflow).max(ay)))
}

// --- Events from the rest of the app ------------------------------------------

/// The player controller's view of the Sonos changed (from its thread).
pub fn sonos_changed(app: &AppHandle, view: SonosView) {
    let Some(state) = app.try_state::<SettingsState>() else { return };
    *state.sonos() = view.clone();
    if app.get_webview_window(LABEL).is_some() {
        let _ = app.emit_to(LABEL, "sonos", view);
    }
}

/// An action worked: the first one turns launch at login on, unless it was
/// decided already (SPEC §7). From the controller's thread.
pub fn action_succeeded(app: &AppHandle) {
    let Some(state) = app.try_state::<SettingsState>() else { return };
    if state.first_success_seen.swap(true, Ordering::SeqCst) {
        return;
    }
    let saved = app.state::<ConfigStore>().get().launch_at_login;
    if !autostart::turn_on_after_success(saved, state.login.available()) {
        return;
    }
    let app = app.clone();
    // Registering the login item asks the OS: not on the controller's thread.
    std::thread::spawn(move || {
        let state = app.state::<SettingsState>();
        match state.login.set(true) {
            Ok(()) => {
                info!("launch at login turned on after the first successful action");
                save(&app, |config| config.launch_at_login = Some(true));
                if app.get_webview_window(LABEL).is_some() {
                    let _ = app.emit_to(LABEL, "changed", ());
                }
            }
            Err(e) => warn!("cannot turn launch at login on: {e}"),
        }
    });
}

// --- The window --------------------------------------------------------------------

/// Opens the window, or brings it to the front. It is destroyed on close,
/// so no webview lives while it is not shown.
pub fn open(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        activate(app);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    tell_player(app, SettingsChange::Refresh);
    let variant = variant(app);
    let width = match variant {
        Variant::Macos => MAC_WIDTH,
        Variant::Windows => WINDOWS_WIDTH,
    };
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title(Text::SettingsTitle.get())
        .inner_size(width, FIRST_HEIGHT)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .visible(false)
        .center();
    #[cfg(target_os = "macos")]
    if variant == Variant::Macos {
        // The tabs are drawn in the toolbar area, under the traffic lights.
        builder = builder.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    }
    match std::env::var("TINYDIAL_SETTINGS_THEME").as_deref() {
        Ok("dark") => builder = builder.theme(Some(Theme::Dark)),
        Ok("light") => builder = builder.theme(Some(Theme::Light)),
        _ => {}
    }
    match builder.build() {
        Ok(window) => {
            info!("settings window opened");
            let handle = app.clone();
            window.on_window_event(move |event| {
                if let WindowEvent::Destroyed = event {
                    info!("settings window closed");
                    end_capture(&handle);
                }
            });
            let handle = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(SHOW_FALLBACK);
                let shown = handle.clone();
                let _ = handle.run_on_main_thread(move || show_window(&shown));
            });
        }
        Err(e) => error!("cannot open the settings window: {e}"),
    }
}

fn show_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(LABEL) else { return };
    if window.is_visible().unwrap_or(true) {
        return;
    }
    let _ = window.show();
    activate(app);
    let _ = window.set_focus();
}

/// macOS: an agent app (no Dock icon) must be activated for its window to
/// come to the front (SPEC §2).
fn activate(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let _ = app.show();
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            #[allow(deprecated)]
            objc2_app_kit::NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// For the dev remote (`--settings-remote`): the window's frame in screen
/// points, `x y width height`, for `screencapture -R`, and its number
/// (macOS, main thread), for `screencapture -l` even when it is covered.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn frame(app: &AppHandle) -> Option<(f64, f64, f64, f64, isize)> {
    let window = app.get_webview_window(LABEL)?;
    let scale = window.scale_factor().ok()?;
    let position = window.outer_position().ok()?.to_logical::<f64>(scale);
    let size = window.outer_size().ok()?.to_logical::<f64>(scale);
    #[cfg(target_os = "macos")]
    // SAFETY: Tauri's pointer is the window's NSWindow, alive while `window` is.
    let number = window.ns_window().ok().map_or(0, |ptr| unsafe { (*ptr.cast::<objc2_app_kit::NSWindow>()).windowNumber() });
    #[cfg(not(target_os = "macos"))]
    let number = 0;
    Some((position.x, position.y, size.width, size.height, number))
}

/// For the dev remote: show the Windows or the macOS layout (the window is
/// opened again), or a tab.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn set_variant(app: &AppHandle, forced: Option<Variant>) {
    *app.state::<SettingsState>().variant.lock().unwrap_or_else(PoisonError::into_inner) = forced;
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.destroy();
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn show_tab(app: &AppHandle, tab: &str) {
    *app.state::<SettingsState>().tab.lock().unwrap_or_else(PoisonError::into_inner) = Some(tab.to_owned());
    let _ = app.emit_to(LABEL, "tab", tab);
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn set_theme(app: &AppHandle, theme: Option<Theme>) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.set_theme(theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

    const MAC: Platform = Platform::MacOs;

    #[test]
    fn changes_are_applied_within_bounds() {
        let mut config = Config::default();
        apply(&mut config, Change::VolumeStep(12));
        apply(&mut config, Change::OsdWidth(340));
        apply(&mut config, Change::OsdScrollSpeed(50));
        apply(&mut config, Change::OsdShowPlayer(true));
        apply(&mut config, Change::SonosEnabled(false));
        apply(&mut config, Change::UpdateCheck(false));
        assert_eq!((config.volume_step, config.osd_width, config.osd_scroll_speed), (12, 340, 50));
        assert!(config.osd_show_player && !config.sonos_enabled && !config.update_check);
        apply(&mut config, Change::VolumeStep(0));
        apply(&mut config, Change::OsdWidth(9000));
        apply(&mut config, Change::OsdScrollSpeed(-4));
        assert_eq!((config.volume_step, config.osd_width, config.osd_scroll_speed), (2, 400, 20));
    }

    #[test]
    fn bubble_defaults_reset_the_whole_group_only() {
        let mut config = Config {
            osd_enabled: false,
            osd_show_player: true,
            osd_width: 360,
            osd_scroll_speed: 55,
            volume_step: 9,
            sonos_enabled: false,
            ..Config::default()
        };
        assert!(!bubble_is_default(&config));
        apply(&mut config, Change::BubbleDefaults);
        assert!(bubble_is_default(&config));
        assert_eq!((config.volume_step, config.sonos_enabled), (9, false), "outside the group: kept");
        for change in [Change::OsdEnabled(false), Change::OsdShowPlayer(true), Change::OsdWidth(300), Change::OsdScrollSpeed(40)] {
            let mut config = Config::default();
            apply(&mut config, change);
            assert!(!bubble_is_default(&config), "{change:?}");
        }
    }

    #[test]
    fn the_webview_sends_tagged_changes() {
        let parse = |json: &str| serde_json::from_str::<Change>(json).unwrap();
        assert_eq!(parse(r#"{"key":"osdWidth","value":300}"#), Change::OsdWidth(300));
        assert_eq!(parse(r#"{"key":"volumeStep","value":7}"#), Change::VolumeStep(7));
        assert_eq!(parse(r#"{"key":"sonosEnabled","value":false}"#), Change::SonosEnabled(false));
        assert_eq!(parse(r#"{"key":"bubbleDefaults"}"#), Change::BubbleDefaults);
        assert_eq!(parse(r#"{"key":"updateCheck","value":false}"#), Change::UpdateCheck(false));
        assert!(serde_json::from_str::<Change>(r#"{"key":"osdWidth","value":"wide"}"#).is_err());
    }

    #[test]
    fn the_controller_hears_what_it_uses() {
        let config = Config { volume_step: 8, ..Config::default() };
        assert_eq!(controller_change(Change::VolumeStep(8), &config), Some(SettingsChange::VolumeStep(8)));
        assert_eq!(controller_change(Change::SonosEnabled(false), &config), Some(SettingsChange::Sonos(false)));
        assert_eq!(controller_change(Change::OsdEnabled(false), &config), Some(SettingsChange::Republish));
        assert_eq!(controller_change(Change::OsdWidth(300), &config), None, "read at each bubble");
    }

    fn status(action: Action, text: &str, status: Status) -> ActionStatus {
        ActionStatus { action, text: text.into(), status }
    }

    #[test]
    fn shortcuts_show_their_keys_and_problems() {
        let config = config::Shortcuts {
            volume_down: String::new(),
            play_pause: "Alt+Space".into(),
            next_track: "Ctrl+Alt+Cmd+Up".into(),
            ..config::Shortcuts::defaults_for(MAC)
        };
        let statuses = [
            status(Action::VolumeUp, "Ctrl+Alt+Cmd+Up", Status::Registered),
            status(Action::VolumeDown, "", Status::Unset),
            status(Action::PlayPause, "Alt+Space", Status::Invalid(ShortcutError::OptionOnly)),
            status(Action::NextTrack, "Ctrl+Alt+Cmd+Up", Status::Conflict(Action::VolumeUp)),
            status(Action::PrevTrack, "Ctrl+Alt+Cmd+Left", Status::Refused("taken".into())),
        ];
        let views = shortcut_views(&config, &statuses, MAC, Lang::Fr);
        let keys = Keys { ctrl: true, alt: true, shift: false, meta: true, key: "↑".into() };
        assert_eq!(views[0], ShortcutView { action: "volume_up", keys: Some(keys.clone()), problem: None });
        assert_eq!(views[1], ShortcutView { action: "volume_down", keys: None, problem: None });
        assert_eq!(views[2].keys, None);
        assert_eq!(views[2].problem.as_deref(), Some("macOS refuse ⌥ ou ⌥⇧ seuls : ajoutez ⌘ ou ⌃."));
        assert_eq!(views[3].keys, Some(keys));
        assert_eq!(views[3].problem.as_deref(), Some("Déjà utilisé par « Volume + »."));
        assert_eq!(
            views[4].problem.as_deref(),
            Some("Refusé par macOS : déjà pris par une autre app ou par le système.")
        );
        let en = shortcut_views(&config, &statuses, MAC, Lang::En);
        assert_eq!(en[3].problem.as_deref(), Some("Already used by “Volume Up”."));
    }

    #[test]
    fn a_status_counts_only_for_the_text_it_was_given() {
        // Saved, not registered yet: no stale problem.
        let config = config::Shortcuts::defaults_for(MAC);
        let statuses = [status(Action::VolumeUp, "Cmd+U", Status::Refused("taken".into()))];
        assert_eq!(shortcut_views(&config, &statuses, MAC, Lang::Fr)[0].problem, None);
    }

    #[test]
    fn capture_problems_say_what_to_do() {
        let option = CaptureError::Invalid(ShortcutError::OptionOnly);
        assert_eq!(capture_problem(&option, Lang::Fr), "macOS refuse ⌥ ou ⌥⇧ seuls : ajoutez ⌘ ou ⌃.");
        assert_eq!(capture_problem(&CaptureError::NeedsModifier, Lang::Fr), "Ajoutez Ctrl, Alt ou Win.");
        assert_eq!(capture_problem(&CaptureError::Taken(Action::PrevTrack), Lang::Fr), "Déjà utilisé par « Précédent ».");
        let media = CaptureError::Invalid(ShortcutError::MediaKey("MediaPlayPause".into()));
        // Windows has no media keys setting (G2 is macOS only).
        let expected = if Platform::CURRENT == Platform::Windows {
            "Media keys aren't supported."
        } else {
            "Media keys aren't shortcuts: turn on “Keyboard media keys” below the list."
        };
        assert_eq!(capture_problem(&media, Lang::En), expected);
    }

    #[test]
    fn the_window_stays_on_screen() {
        let area = (0, 50, 3000, 1900);
        assert_eq!(place((700, 600), (1200, 960), area, true), Some((900, 520)), "centred when it opens");
        assert_eq!(place((0, 0), (1200, 2400), area, true), Some((900, 50)), "taller than the screen: top of the area");
        assert_eq!(place((700, 600), (1200, 1000), area, false), None, "its top stays");
        assert_eq!(place((700, 600), (1200, 1400), area, false), Some((700, 550)), "raised to fit");
        assert_eq!(place((700, 600), (1200, 2400), area, false), Some((700, 50)), "never above the area");
    }

    #[test]
    fn the_view_serializes_as_the_webview_reads_it() {
        let shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SUPER), Code::KeyQ);
        let keys = serde_json::to_value(Keys::of(&shortcut, MAC, Lang::Fr)).unwrap();
        assert_eq!(keys["ctrl"], true);
        assert_eq!(keys["meta"], true);
        assert_eq!(keys["key"], "Q");
        let limits = serde_json::to_value(&LIMITS).unwrap();
        assert_eq!(limits["width"], serde_json::json!([260, 400, 20]));
        assert_eq!(limits["scrollSpeed"], serde_json::json!([20, 60, 5]));
        assert_eq!(limits["volumeStep"], serde_json::json!([2, 50, 1]));
    }
}
