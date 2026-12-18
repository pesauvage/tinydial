//! Global shortcuts (SPEC §2, §7 *Raccourcis*).
//!
//! The shortcuts are read from `[shortcuts]` in the config, checked, and
//! registered with the OS through `tauri-plugin-global-shortcut`
//! (`RegisterEventHotKey` on macOS, `RegisterHotKey` on Windows): there is no
//! keyboard hook. Each key event reaches a single handler as an
//! [`ActionEvent`]; Volume ± also repeat in software while held ([`repeat`]).
//!
//! Problems never stop the app: an empty, invalid, duplicated or refused
//! shortcut is logged and kept as a [`Status`] for the tray and the Settings.

pub mod label;
mod repeat;

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};
use tracing::{info, warn};

use crate::config::{self, Platform};
use repeat::Dispatcher;
pub use repeat::RepeatTiming;

/// What a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    VolumeUp,
    VolumeDown,
    PlayPause,
    NextTrack,
    PrevTrack,
    /// Mute or unmute (SPEC §4 *Couper le son*).
    Mute,
    /// Shuffle on or off.
    Shuffle,
    /// Repeat on or off.
    Repeat,
}

impl Action {
    /// Every action, in the order of the config file. When two actions share
    /// a shortcut, the first one in this order keeps it. The Settings show
    /// them in another order (SPEC §7).
    pub const ALL: [Action; 8] = [
        Action::VolumeUp,
        Action::VolumeDown,
        Action::PlayPause,
        Action::NextTrack,
        Action::PrevTrack,
        Action::Mute,
        Action::Shuffle,
        Action::Repeat,
    ];

    /// The action's key in the `[shortcuts]` table.
    pub fn config_key(self) -> &'static str {
        match self {
            Action::VolumeUp => "volume_up",
            Action::VolumeDown => "volume_down",
            Action::PlayPause => "play_pause",
            Action::NextTrack => "next_track",
            Action::PrevTrack => "prev_track",
            Action::Mute => "mute",
            Action::Shuffle => "shuffle",
            Action::Repeat => "repeat",
        }
    }

    /// The action whose key in the `[shortcuts]` table is `key`.
    pub fn from_config_key(key: &str) -> Option<Action> {
        Self::ALL.into_iter().find(|action| action.config_key() == key)
    }

    /// Only Volume ± repeat while held (SPEC §4 *Volume ±*).
    pub fn repeats(self) -> bool {
        matches!(self, Action::VolumeUp | Action::VolumeDown)
    }

    pub fn shortcut_text(self, shortcuts: &config::Shortcuts) -> &str {
        match self {
            Action::VolumeUp => &shortcuts.volume_up,
            Action::VolumeDown => &shortcuts.volume_down,
            Action::PlayPause => &shortcuts.play_pause,
            Action::NextTrack => &shortcuts.next_track,
            Action::PrevTrack => &shortcuts.prev_track,
            Action::Mute => &shortcuts.mute,
            Action::Shuffle => &shortcuts.shuffle,
            Action::Repeat => &shortcuts.repeat,
        }
    }

    pub fn set_shortcut_text(self, shortcuts: &mut config::Shortcuts, text: String) {
        let slot = match self {
            Action::VolumeUp => &mut shortcuts.volume_up,
            Action::VolumeDown => &mut shortcuts.volume_down,
            Action::PlayPause => &mut shortcuts.play_pause,
            Action::NextTrack => &mut shortcuts.next_track,
            Action::PrevTrack => &mut shortcuts.prev_track,
            Action::Mute => &mut shortcuts.mute,
            Action::Shuffle => &mut shortcuts.shuffle,
            Action::Repeat => &mut shortcuts.repeat,
        };
        *slot = text;
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.config_key())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    /// The shortcut went down.
    Pressed,
    /// Software repeat while the shortcut is held (Volume ± only).
    Repeated,
    /// The shortcut went up.
    Released,
}

/// What the handler receives. Act on `Pressed` and `Repeated`; `Released`
/// is informational.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionEvent {
    pub action: Action,
    pub state: KeyState,
}

/// Why a shortcut text cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutError {
    /// A `+` with nothing on one side, as in `"Ctrl++Up"`.
    EmptyPart,
    /// Only modifiers, as in `"Ctrl+Alt"`.
    MissingKey,
    /// A part before the key that is not a modifier, as in `"Up+Ctrl"`.
    NotAModifier(String),
    /// A key name that is not recognised.
    UnknownKey(String),
    /// The keyboard's media keys are not shortcuts: they have their own
    /// setting (G2, SPEC §7).
    MediaKey(String),
    /// macOS 15+ refuses Option, or Option and Shift, as the only modifiers
    /// (SPEC §7). Any other combination works, even a key alone.
    OptionOnly,
}

impl fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShortcutError::EmptyPart => f.write_str("empty part around a '+'"),
            ShortcutError::MissingKey => f.write_str("no key after the modifiers"),
            ShortcutError::NotAModifier(part) => {
                write!(f, "\"{part}\" is not a modifier (the key must come last)")
            }
            ShortcutError::UnknownKey(key) => write!(f, "unknown key \"{key}\""),
            ShortcutError::MediaKey(key) => write!(f, "media key \"{key}\" is not supported"),
            ShortcutError::OptionOnly => f.write_str("macOS refuses Option or Option+Shift as the only modifiers"),
        }
    }
}

impl std::error::Error for ShortcutError {}

/// Parses a shortcut from the config, such as `"Ctrl+Alt+Cmd+Up"`: modifiers
/// first, then one key, joined by `+`, case-insensitive. An empty text means
/// no shortcut (`Ok(None)`).
///
/// - Modifiers: `Ctrl`/`Control`, `Alt`/`Option`, `Cmd`/`Command`/`Super`/`Win`,
///   `Shift`.
/// - Keys: the plugin's names, which include the physical key codes of
///   `KeyboardEvent.code` used by the Settings (SPEC §7): `Up` or `ArrowUp`,
///   `A` or `KeyA`, `1` or `Digit1`, `Space`, `F13`…
pub fn parse(text: &str, platform: Platform) -> Result<Option<Shortcut>, ShortcutError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let parts: Vec<&str> = text.split('+').map(str::trim).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return Err(ShortcutError::EmptyPart);
    }
    let (key, modifier_parts) = parts.split_last().expect("split yields at least one part");
    let mut modifiers = Modifiers::empty();
    for part in modifier_parts {
        modifiers |= modifier(part).ok_or_else(|| ShortcutError::NotAModifier((*part).to_owned()))?;
    }
    if modifier(key).is_some() {
        return Err(ShortcutError::MissingKey);
    }
    let code = parse_key(key)?;
    if platform == Platform::MacOs
        && modifiers.contains(Modifiers::ALT)
        && !modifiers.intersects(Modifiers::CONTROL | Modifiers::SUPER)
    {
        return Err(ShortcutError::OptionOnly);
    }
    Ok(Some(Shortcut::new(Some(modifiers), code)))
}

fn modifier(name: &str) -> Option<Modifiers> {
    Some(match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Modifiers::CONTROL,
        "alt" | "option" | "opt" => Modifiers::ALT,
        "cmd" | "command" | "super" | "meta" | "win" => Modifiers::SUPER,
        "shift" => Modifiers::SHIFT,
        _ => return None,
    })
}

fn parse_key(name: &str) -> Result<Code, ShortcutError> {
    // A lone key goes through the plugin's own key table, so that every name
    // it knows is accepted here, with the same aliases.
    let code = name
        .parse::<Shortcut>()
        .map_err(|_| ShortcutError::UnknownKey(name.to_owned()))?
        .key;
    if is_media_key(code) {
        return Err(ShortcutError::MediaKey(name.to_owned()));
    }
    Ok(code)
}

/// Keys that the plugin catches with an event tap on macOS, which needs the
/// Accessibility permission: they have their own setting instead
/// ([`crate::media_keys`]).
fn is_media_key(code: Code) -> bool {
    matches!(
        code,
        Code::AudioVolumeDown
            | Code::AudioVolumeUp
            | Code::AudioVolumeMute
            | Code::MediaPlay
            | Code::MediaPause
            | Code::MediaPlayPause
            | Code::MediaStop
            | Code::MediaTrackNext
            | Code::MediaTrackPrevious
    )
}

/// A combination typed in Settings (SPEC §7 *Raccourcis*): the physical
/// key (`KeyboardEvent.code`, which works whatever the layout) and the
/// modifiers held. `meta` is Cmd on macOS, the Windows key on Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Captured {
    pub code: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub meta: bool,
}

/// The config's text for a captured combination, modifiers first:
/// `"Ctrl+Alt+Cmd+Up"`, `"Ctrl+Shift+A"`, `"Ctrl+Alt+Win+F13"`. Key names
/// are those of `KeyboardEvent.code`, shortened where the config has a
/// shorter name (`ArrowUp` → `Up`, `KeyA` → `A`, `Digit1` → `1`).
pub fn captured_text(captured: &Captured, platform: Platform) -> String {
    let code = captured.code.trim();
    let key = code
        .strip_prefix("Arrow")
        .or_else(|| code.strip_prefix("Key").filter(|k| k.len() == 1))
        .or_else(|| code.strip_prefix("Digit").filter(|k| k.len() == 1))
        .unwrap_or(code);
    let meta = match platform {
        Platform::MacOs => "Cmd",
        Platform::Windows => "Win",
    };
    let modifiers = [(captured.ctrl, "Ctrl"), (captured.alt, "Alt"), (captured.shift, "Shift"), (captured.meta, meta)];
    let mut parts: Vec<&str> = modifiers.iter().filter(|(held, _)| *held).map(|(_, name)| *name).collect();
    parts.push(key);
    parts.join("+")
}

/// Why Settings refuse a combination (it is not saved).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureError {
    /// Not a usable shortcut (Option alone on macOS, unknown key, media
    /// key…).
    Invalid(ShortcutError),
    /// Another action has the same keys.
    Taken(Action),
}

/// Checks a combination typed in Settings for `action`, against the other
/// actions' shortcuts. Returns the shortcut to save; the OS may still
/// refuse it when it is registered. A key without modifiers is accepted on
/// both systems (F24 alone, from a programmable keyboard): choosing a
/// sensible one is the user's call (SPEC §7 *Modificateurs*).
pub fn check_capture(
    shortcuts: &config::Shortcuts,
    action: Action,
    text: &str,
    platform: Platform,
) -> Result<Shortcut, CaptureError> {
    let shortcut = parse(text, platform)
        .map_err(CaptureError::Invalid)?
        .ok_or(CaptureError::Invalid(ShortcutError::MissingKey))?;
    let taken = Action::ALL.into_iter().filter(|other| *other != action).find(|other| {
        matches!(parse(other.shortcut_text(shortcuts), platform), Ok(Some(theirs)) if same_keys(&theirs, &shortcut))
    });
    match taken {
        Some(other) => Err(CaptureError::Taken(other)),
        None => Ok(shortcut),
    }
}

/// Where an action's shortcut stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Empty in the config (cleared on purpose).
    Unset,
    Registered,
    Invalid(ShortcutError),
    /// Same shortcut as this other action, which keeps it.
    Conflict(Action),
    /// The OS refused it (taken by another app, or reserved), with its reason.
    Refused(String),
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Status::Unset => f.write_str("not set"),
            Status::Registered => f.write_str("registered"),
            Status::Invalid(error) => write!(f, "invalid: {error}"),
            Status::Conflict(other) => write!(f, "same shortcut as {other}, not registered"),
            Status::Refused(reason) => write!(f, "refused by the OS: {reason}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionStatus {
    pub action: Action,
    /// The shortcut as written in the config.
    pub text: String,
    pub status: Status,
}

/// Parses every action's shortcut and spots duplicates. Returns, per action,
/// the shortcut to register, or the status that explains why there is none.
fn plan(shortcuts: &config::Shortcuts, platform: Platform) -> Vec<(Action, Result<Shortcut, Status>)> {
    let mut planned: Vec<(Action, Result<Shortcut, Status>)> = Vec::new();
    for action in Action::ALL {
        let result = match parse(action.shortcut_text(shortcuts), platform) {
            Ok(Some(shortcut)) => {
                let owner = planned.iter().find_map(|(other, result)| match result {
                    Ok(taken) if same_keys(taken, &shortcut) => Some(*other),
                    _ => None,
                });
                match owner {
                    Some(other) => Err(Status::Conflict(other)),
                    None => Ok(shortcut),
                }
            }
            Ok(None) => Err(Status::Unset),
            Err(error) => Err(Status::Invalid(error)),
        };
        planned.push((action, result));
    }
    planned
}

fn same_keys(a: &Shortcut, b: &Shortcut) -> bool {
    a.mods == b.mods && a.key == b.key
}

/// Owns the registered shortcuts and their statuses (Tauri managed state).
pub struct ShortcutManager {
    dispatcher: Arc<Dispatcher>,
    statuses: Mutex<Vec<ActionStatus>>,
}

impl ShortcutManager {
    /// `handler` receives every action event: on the main thread for presses
    /// and releases, on a timer thread for repeats. It must return quickly.
    pub fn new(handler: impl Fn(ActionEvent) + Send + Sync + 'static) -> Self {
        Self {
            dispatcher: Dispatcher::new(handler),
            statuses: Mutex::new(Vec::new()),
        }
    }

    /// Registers the shortcuts of `shortcuts`, replacing any registered
    /// before (the Settings will call it again after a change). Returns and
    /// keeps the status of each action.
    pub fn register(&self, app: &AppHandle, shortcuts: &config::Shortcuts) -> Vec<ActionStatus> {
        let global = app.global_shortcut();
        if let Err(e) = global.unregister_all() {
            warn!("cannot unregister the previous shortcuts: {e}");
        }
        self.dispatcher.stop_repeat();

        let statuses: Vec<ActionStatus> = plan(shortcuts, Platform::CURRENT)
            .into_iter()
            .map(|(action, planned)| {
                let status = match planned {
                    Ok(shortcut) => match label::os_shortcut(&shortcut) {
                        Some(os_shortcut) => {
                            if os_shortcut.key != shortcut.key {
                                info!("shortcut {action}: key {} gives {} on this keyboard layout", shortcut.key, os_shortcut.key);
                            }
                            let dispatcher = Arc::clone(&self.dispatcher);
                            let registered = global.on_shortcut(os_shortcut, move |_app, shortcut, event| {
                                dispatcher.on_key(action, shortcut.mods, event.state);
                            });
                            match registered {
                                Ok(()) => Status::Registered,
                                Err(e) => Status::Refused(e.to_string()),
                            }
                        }
                        None => Status::Refused(format!("no virtual key for {} on this keyboard layout", shortcut.key)),
                    },
                    Err(status) => status,
                };
                let text = action.shortcut_text(shortcuts).to_owned();
                match status {
                    Status::Registered => info!("shortcut {action} = \"{text}\": {status}"),
                    _ => warn!("shortcut {action} = \"{text}\": {status}"),
                }
                ActionStatus { action, text, status }
            })
            .collect();

        let registered = statuses.iter().filter(|s| s.status == Status::Registered).count();
        info!("{registered} of {} shortcuts registered", statuses.len());
        *self.lock() = statuses.clone();
        statuses
    }

    /// Unregisters every shortcut, while Settings capture a new one (SPEC
    /// §7): the combination typed must reach the window, not Tinydial.
    /// [`register`](Self::register) brings them back.
    pub fn suspend(&self, app: &AppHandle) {
        self.dispatcher.stop_repeat();
        match app.global_shortcut().unregister_all() {
            Ok(()) => info!("shortcuts suspended for a capture"),
            Err(e) => warn!("cannot suspend the shortcuts: {e}"),
        }
    }

    /// The status of each action after the last [`register`](Self::register).
    pub fn statuses(&self) -> Vec<ActionStatus> {
        self.lock().clone()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<ActionStatus>> {
        self.statuses.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: Platform = Platform::MacOs;
    const WIN: Platform = Platform::Windows;

    fn shortcut(modifiers: Modifiers, code: Code) -> Option<Shortcut> {
        Some(Shortcut::new(Some(modifiers), code))
    }

    #[test]
    fn parses_the_default_shortcuts() {
        let hyper = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER;
        let mac = config::Shortcuts::defaults_for(MAC);
        assert_eq!(parse(&mac.volume_up, MAC), Ok(shortcut(hyper, Code::ArrowUp)));
        assert_eq!(parse(&mac.volume_down, MAC), Ok(shortcut(hyper, Code::ArrowDown)));
        assert_eq!(parse(&mac.play_pause, MAC), Ok(shortcut(hyper, Code::Space)));
        assert_eq!(parse(&mac.next_track, MAC), Ok(shortcut(hyper, Code::ArrowRight)));
        assert_eq!(parse(&mac.prev_track, MAC), Ok(shortcut(hyper, Code::ArrowLeft)));

        let meh = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT;
        let windows = config::Shortcuts::defaults_for(WIN);
        assert_eq!(parse(&windows.volume_up, WIN), Ok(shortcut(meh, Code::ArrowUp)));
        assert_eq!(parse(&windows.prev_track, WIN), Ok(shortcut(meh, Code::ArrowLeft)));
    }

    #[test]
    fn accepts_aliases_case_and_spaces() {
        let expected = shortcut(Modifiers::CONTROL | Modifiers::SUPER, Code::ArrowUp);
        for text in [
            "Ctrl+Cmd+Up",
            "control+command+ArrowUp",
            " cmd + ctrl + up ",
            "CTRL+SUPER+arrowup",
            "Ctrl+Meta+Up",
        ] {
            assert_eq!(parse(text, MAC), Ok(expected), "{text}");
        }
        assert_eq!(parse("Option+Cmd+KeyA", MAC), Ok(shortcut(Modifiers::ALT | Modifiers::SUPER, Code::KeyA)));
        assert_eq!(parse("Ctrl+A", MAC), Ok(shortcut(Modifiers::CONTROL, Code::KeyA)));
        assert_eq!(parse("Ctrl+Digit1", MAC), Ok(shortcut(Modifiers::CONTROL, Code::Digit1)));
        assert_eq!(parse("Ctrl+Shift+F13", MAC), Ok(shortcut(Modifiers::CONTROL | Modifiers::SHIFT, Code::F13)));
        assert_eq!(parse("Win+Space", WIN), Ok(shortcut(Modifiers::SUPER, Code::Space)));
    }

    #[test]
    fn empty_text_means_no_shortcut() {
        assert_eq!(parse("", MAC), Ok(None));
        assert_eq!(parse("   ", WIN), Ok(None));
    }

    #[test]
    fn rejects_malformed_text() {
        assert_eq!(parse("Ctrl++Up", MAC), Err(ShortcutError::EmptyPart));
        assert_eq!(parse("Ctrl+Up+", MAC), Err(ShortcutError::EmptyPart));
        assert_eq!(parse("+Up", MAC), Err(ShortcutError::EmptyPart));
        assert_eq!(parse("Ctrl+Alt", MAC), Err(ShortcutError::MissingKey));
        assert_eq!(parse("Shift", WIN), Err(ShortcutError::MissingKey));
        assert_eq!(parse("Up+Ctrl", MAC), Err(ShortcutError::NotAModifier("Up".into())));
        assert_eq!(parse("Ctrl+Hyper+Up", MAC), Err(ShortcutError::NotAModifier("Hyper".into())));
        assert_eq!(parse("Ctrl+Up+Down", MAC), Err(ShortcutError::NotAModifier("Up".into())));
    }

    #[test]
    fn rejects_unknown_and_media_keys() {
        assert_eq!(parse("Ctrl+Alt+Cmd+Upp", MAC), Err(ShortcutError::UnknownKey("Upp".into())));
        assert_eq!(parse("Ctrl+é", MAC), Err(ShortcutError::UnknownKey("é".into())));
        assert_eq!(parse("Ctrl+Plus", WIN), Err(ShortcutError::UnknownKey("Plus".into())));
        assert_eq!(
            parse("Ctrl+MediaPlayPause", MAC),
            Err(ShortcutError::MediaKey("MediaPlayPause".into()))
        );
        assert_eq!(parse("Ctrl+VolumeUp", WIN), Err(ShortcutError::MediaKey("VolumeUp".into())));
    }

    #[test]
    fn macos_refuses_option_alone() {
        for text in ["Alt+Up", "Alt+Shift+Up", "Option+F13"] {
            assert_eq!(parse(text, MAC), Err(ShortcutError::OptionOnly), "{text}");
            assert!(parse(text, WIN).unwrap().is_some(), "{text} on Windows");
        }
        // Any other combination, even a key alone (SPEC §7, G2).
        for text in ["F13", "Shift+F13", "Cmd+Up", "Ctrl+Up", "Alt+Cmd+Up", "Ctrl+Alt+Shift+Up", "F20"] {
            assert!(parse(text, MAC).unwrap().is_some(), "{text}");
        }
    }

    #[test]
    fn errors_read_well_in_the_log() {
        assert_eq!(
            Status::Invalid(ShortcutError::UnknownKey("Upp".into())).to_string(),
            "invalid: unknown key \"Upp\""
        );
        assert_eq!(
            Status::Conflict(Action::VolumeUp).to_string(),
            "same shortcut as volume_up, not registered"
        );
    }

    fn statuses(planned: &[(Action, Result<Shortcut, Status>)]) -> Vec<(Action, Option<Status>)> {
        planned
            .iter()
            .map(|(action, result)| (*action, result.as_ref().err().cloned()))
            .collect()
    }

    #[test]
    fn plans_the_defaults_without_problem() {
        for platform in [MAC, WIN] {
            let planned = plan(&config::Shortcuts::defaults_for(platform), platform);
            let actions: Vec<Action> = planned.iter().map(|(action, _)| *action).collect();
            assert_eq!(actions, Action::ALL);
            // Mute, Shuffle and Repeat have no default shortcut (SPEC §7).
            for (action, result) in &planned {
                match action {
                    Action::Mute | Action::Shuffle | Action::Repeat => assert_eq!(result.as_ref().err(), Some(&Status::Unset)),
                    _ => assert!(result.is_ok(), "{planned:?}"),
                }
            }
        }
    }

    #[test]
    fn duplicates_keep_the_first_action() {
        let shortcuts = config::Shortcuts {
            play_pause: "Ctrl+Alt+Cmd+Up".into(),
            // Same keys, written differently.
            prev_track: "cmd+alt+ctrl+ArrowUp".into(),
            next_track: String::new(),
            ..config::Shortcuts::defaults_for(MAC)
        };
        let planned = plan(&shortcuts, MAC);
        assert_eq!(
            statuses(&planned),
            [
                (Action::VolumeUp, None),
                (Action::VolumeDown, None),
                (Action::PlayPause, Some(Status::Conflict(Action::VolumeUp))),
                (Action::NextTrack, Some(Status::Unset)),
                (Action::PrevTrack, Some(Status::Conflict(Action::VolumeUp))),
                (Action::Mute, Some(Status::Unset)),
                (Action::Shuffle, Some(Status::Unset)),
                (Action::Repeat, Some(Status::Unset)),
            ]
        );
    }

    #[test]
    fn invalid_or_unset_shortcuts_conflict_with_nothing() {
        let shortcuts = config::Shortcuts {
            volume_up: "Alt+Up".into(),
            volume_down: String::new(),
            play_pause: "Ctrl+Alt+Cmd+Upp".into(),
            next_track: "Alt+Up".into(),
            prev_track: String::new(),
            mute: "Ctrl+Alt+Cmd+M".into(),
            shuffle: "Ctrl+Alt+Cmd+Up".into(),
            repeat: String::new(),
        };
        let planned = plan(&shortcuts, MAC);
        assert_eq!(
            statuses(&planned),
            [
                (Action::VolumeUp, Some(Status::Invalid(ShortcutError::OptionOnly))),
                (Action::VolumeDown, Some(Status::Unset)),
                (Action::PlayPause, Some(Status::Invalid(ShortcutError::UnknownKey("Upp".into())))),
                (Action::NextTrack, Some(Status::Invalid(ShortcutError::OptionOnly))),
                (Action::PrevTrack, Some(Status::Unset)),
                (Action::Mute, None),
                (Action::Shuffle, None),
                (Action::Repeat, Some(Status::Unset)),
            ]
        );
    }

    #[test]
    fn different_modifiers_are_not_a_conflict() {
        let shortcuts = config::Shortcuts {
            volume_down: "Ctrl+Alt+Up".into(),
            ..config::Shortcuts::defaults_for(MAC)
        };
        assert!(plan(&shortcuts, MAC).iter().all(|(_, result)| !matches!(result, Err(Status::Conflict(_)))));
    }

    fn captured(code: &str, mods: &str) -> Captured {
        Captured {
            code: code.into(),
            ctrl: mods.contains('c'),
            alt: mods.contains('a'),
            shift: mods.contains('s'),
            meta: mods.contains('m'),
        }
    }

    #[test]
    fn captured_combinations_become_config_text() {
        assert_eq!(captured_text(&captured("ArrowUp", "cam"), MAC), "Ctrl+Alt+Cmd+Up");
        assert_eq!(captured_text(&captured("Space", "cam"), MAC), "Ctrl+Alt+Cmd+Space");
        assert_eq!(captured_text(&captured("KeyA", "cs"), MAC), "Ctrl+Shift+A");
        assert_eq!(captured_text(&captured("Digit7", "m"), MAC), "Cmd+7");
        assert_eq!(captured_text(&captured("F13", "camsx"), WIN), "Ctrl+Alt+Shift+Win+F13");
        assert_eq!(captured_text(&captured("Semicolon", "c"), WIN), "Ctrl+Semicolon");
        // Each text parses back to the keys typed, whatever the layout.
        let hyper = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER;
        assert_eq!(parse(&captured_text(&captured("ArrowUp", "cam"), MAC), MAC), Ok(shortcut(hyper, Code::ArrowUp)));
        assert_eq!(parse("Ctrl+Shift+A", MAC), Ok(shortcut(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyA)));
        assert_eq!(parse("Ctrl+Semicolon", WIN), Ok(shortcut(Modifiers::CONTROL, Code::Semicolon)));
        assert_eq!(parse("Cmd+7", MAC), Ok(shortcut(Modifiers::SUPER, Code::Digit7)));
    }

    #[test]
    fn the_defaults_are_what_a_capture_writes() {
        for (platform, mods) in [(MAC, "cam"), (WIN, "cas")] {
            let defaults = config::Shortcuts::defaults_for(platform);
            let typed = [("ArrowUp", &defaults.volume_up), ("Space", &defaults.play_pause), ("ArrowLeft", &defaults.prev_track)];
            for (code, expected) in typed {
                assert_eq!(&captured_text(&captured(code, mods), platform), expected);
            }
        }
    }

    #[test]
    fn a_capture_refuses_only_option_alone_on_macos() {
        let defaults = config::Shortcuts::defaults_for(MAC);
        let check = |code, mods| check_capture(&defaults, Action::NextTrack, &captured_text(&captured(code, mods), MAC), MAC);
        assert_eq!(check("KeyN", "a"), Err(CaptureError::Invalid(ShortcutError::OptionOnly)));
        assert_eq!(check("KeyN", "as"), Err(CaptureError::Invalid(ShortcutError::OptionOnly)));
        assert!(check("F13", "").is_ok());
        assert!(check("F13", "s").is_ok());
        assert!(check("KeyN", "am").is_ok());
        assert!(check("KeyN", "m").is_ok());
        assert!(check("KeyN", "c").is_ok());
    }

    #[test]
    fn a_capture_takes_any_key_on_windows() {
        let defaults = config::Shortcuts::defaults_for(WIN);
        let check = |code: &str, mods: &str| check_capture(&defaults, Action::NextTrack, &captured_text(&captured(code, mods), WIN), WIN);
        // F13 to F24 alone (a programmable keyboard), or any key the user picks.
        let f_keys = [
            Code::F13, Code::F14, Code::F15, Code::F16, Code::F17, Code::F18,
            Code::F19, Code::F20, Code::F21, Code::F22, Code::F23, Code::F24,
        ];
        for (n, key) in (13..=24).zip(f_keys) {
            let code = format!("F{n}");
            assert_eq!(captured_text(&captured(&code, ""), WIN), code);
            let shortcut = check(&code, "").unwrap();
            assert_eq!((shortcut.mods, shortcut.key), (Modifiers::empty(), key));
        }
        assert!(check("ArrowUp", "").is_ok());
        assert!(check("ArrowUp", "s").is_ok());
        assert!(check("KeyN", "").is_ok());
        assert!(check("KeyN", "a").is_ok());
        // Option alone is a macOS limit only.
        assert!(check("KeyN", "as").is_ok());
        assert!(check("KeyN", "c").is_ok());
        assert!(check("KeyN", "m").is_ok());
    }

    #[test]
    fn a_capture_refuses_another_actions_keys() {
        let defaults = config::Shortcuts::defaults_for(MAC);
        assert_eq!(
            check_capture(&defaults, Action::NextTrack, "Cmd+Alt+Ctrl+Up", MAC),
            Err(CaptureError::Taken(Action::VolumeUp))
        );
        // Its own keys again: fine (typed again after a ✕ or by mistake).
        assert!(check_capture(&defaults, Action::VolumeUp, "Ctrl+Alt+Cmd+Up", MAC).is_ok());
        // Same key, other modifiers: no conflict.
        assert!(check_capture(&defaults, Action::NextTrack, "Ctrl+Cmd+Up", MAC).is_ok());
        // An empty or invalid shortcut takes nothing.
        let shortcuts = config::Shortcuts { volume_up: String::new(), volume_down: "Alt+Up".into(), ..defaults };
        assert!(check_capture(&shortcuts, Action::NextTrack, "Ctrl+Alt+Cmd+Up", MAC).is_ok());
    }

    #[test]
    fn a_capture_refuses_media_and_unknown_keys() {
        let defaults = config::Shortcuts::defaults_for(MAC);
        assert_eq!(
            check_capture(&defaults, Action::PlayPause, "Cmd+MediaPlayPause", MAC),
            Err(CaptureError::Invalid(ShortcutError::MediaKey("MediaPlayPause".into())))
        );
        assert_eq!(
            check_capture(&defaults, Action::PlayPause, "Cmd+Unidentified", MAC),
            Err(CaptureError::Invalid(ShortcutError::UnknownKey("Unidentified".into())))
        );
        assert_eq!(check_capture(&defaults, Action::PlayPause, "", MAC), Err(CaptureError::Invalid(ShortcutError::MissingKey)));
    }

    #[test]
    fn actions_by_config_key() {
        for action in Action::ALL {
            assert_eq!(Action::from_config_key(action.config_key()), Some(action));
        }
        assert_eq!(Action::from_config_key("mute"), Some(Action::Mute));
        assert_eq!(Action::from_config_key("like"), None);
        let mut shortcuts = config::Shortcuts::defaults_for(MAC);
        Action::NextTrack.set_shortcut_text(&mut shortcuts, "Cmd+N".into());
        assert_eq!(shortcuts.next_track, "Cmd+N");
        assert_eq!(Action::NextTrack.shortcut_text(&shortcuts), "Cmd+N");
    }

    #[test]
    fn only_volume_repeats() {
        let repeating: Vec<Action> = Action::ALL.into_iter().filter(|a| a.repeats()).collect();
        assert_eq!(repeating, [Action::VolumeUp, Action::VolumeDown]);
    }
}
