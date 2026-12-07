//! The keyboard's media keys (SPEC §4 *Touches média du clavier*, G2): ⏯, ⏭,
//! ⏮, Mute, Volume − and Volume +.
//!
//! Off by default (SPEC §7). On macOS they need the Accessibility permission:
//! an active event tap at the session level ([`macos`]) sees each key and,
//! for each one, either takes it (the key never reaches the system, and goes
//! to the player controller as an [`Action`]) or lets it through, untouched.
//! The tap only asks for `NX_SYSDEFINED` events: no other key reaches it.
//!
//! The choice ([`decide`]): the keys drive what plays. Tinydial takes a key
//! only when the music plays away from this Mac (a Sonos group, the Spotify
//! app over Spotify Connect, an API device); otherwise the system does what
//! it always does. Exception: ⏯ right after a pause made by Tinydial resumes
//! that player, as long as nothing else has played since.
//!
//! The choice is made at the key press, from the [`Route`] the player
//! controller publishes. A route older than [`FRESH`] is read again first
//! (the key waits [`WAIT`] at most), so that a Sonos started from a phone
//! counts at once. A held key keeps the choice of its press: the repeats the
//! system sends (Volume ±) follow it.
//!
//! Windows (milestone C): a low-level keyboard hook (`WH_KEYBOARD_LL`), no
//! permission; nothing is written here yet ([`MediaKeys::start`] does
//! nothing).

// The choice and its tests are shared; on Windows nothing calls them until C.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[cfg(target_os = "macos")]
mod macos;

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tracing::{debug, info};

use crate::player::Player;
use crate::shortcuts::Action;

/// A route older than this is read again before a key is decided.
pub const FRESH: Duration = Duration::from_secs(2);
/// How long a key waits for that read; then the route known decides.
pub const WAIT: Duration = Duration::from_millis(150);

/// A media key of the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    Next,
    Previous,
    Mute,
    VolumeUp,
    VolumeDown,
}

impl MediaKey {
    const ALL: [MediaKey; 6] = [
        MediaKey::PlayPause,
        MediaKey::Next,
        MediaKey::Previous,
        MediaKey::Mute,
        MediaKey::VolumeUp,
        MediaKey::VolumeDown,
    ];

    /// The key of an `NX_KEYTYPE_*` code (IOKit's `ev_keymap.h`). An Apple
    /// keyboard's ⏭ and ⏮ send `FAST` (19) and `REWIND` (20), other
    /// keyboards `NEXT` (17) and `PREVIOUS` (18) (G2, trial 3).
    pub fn from_nx(code: u32) -> Option<MediaKey> {
        Some(match code {
            0 => MediaKey::VolumeUp,
            1 => MediaKey::VolumeDown,
            7 => MediaKey::Mute,
            16 => MediaKey::PlayPause,
            17 | 19 => MediaKey::Next,
            18 | 20 => MediaKey::Previous,
            _ => return None,
        })
    }

    pub fn action(self) -> Action {
        match self {
            MediaKey::PlayPause => Action::PlayPause,
            MediaKey::Next => Action::NextTrack,
            MediaKey::Previous => Action::PrevTrack,
            MediaKey::Mute => Action::Mute,
            MediaKey::VolumeUp => Action::VolumeUp,
            MediaKey::VolumeDown => Action::VolumeDown,
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|k| *k == self).expect("every key is in ALL")
    }
}

/// A media key event: the key, down or up, and whether the system repeats it
/// (a held key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: MediaKey,
    pub down: bool,
    pub repeat: bool,
}

/// Decodes the `data1` of an `NX_SYSDEFINED` event of subtype 8
/// (`NX_SUBTYPE_AUX_CONTROL_BUTTONS`): the key code in bits 16–31, the state
/// in bits 8–15 (`0xA` down, `0xB` up), the repeat flag in bit 0. `None` for
/// the other keys (brightness, keyboard backlight…).
pub fn decode(data1: i64) -> Option<KeyEvent> {
    let data1 = data1 as u64;
    let code = ((data1 >> 16) & 0xFFFF) as u32;
    let down = match (data1 >> 8) & 0xFF {
        0x0A => true,
        0x0B => false,
        _ => return None,
    };
    Some(KeyEvent { key: MediaKey::from_nx(code)?, down, repeat: data1 & 1 != 0 })
}

/// Where the target plays, as far as the keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A Sonos group or a Spotify API device: away from this Mac.
    Away,
    /// The local Spotify app: on this Mac, or away over Spotify Connect.
    /// Core Audio tells, at the key press.
    SpotifyApp,
}

/// What the player controller knows of its target, for the keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Route {
    /// The target's place; `None` without a target (rule 8).
    pub place: Option<Place>,
    /// The target plays.
    pub playing: bool,
    /// Tinydial paused this target, away from this Mac, at this time: ⏯
    /// resumes it. Cleared when anything plays.
    pub paused_by_tinydial: Option<Instant>,
    /// When the players were last read; `None` before the first read.
    pub read_at: Option<Instant>,
}

/// Why a key goes to Tinydial or to the system, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A modifier is held (⌥⇧ + Volume: the system's fine steps).
    Modifier,
    /// No player (rule 8).
    NoPlayer,
    /// The target plays away from this Mac: a Sonos group, an API device.
    PlaysAway,
    /// The Spotify app plays, but not on this Mac: Spotify Connect.
    SpotifyConnect,
    /// The Spotify app plays on this Mac.
    SpotifyOnMac,
    /// ⏯ after a pause made by Tinydial: it resumes that player.
    Resume,
    /// ⏯ after a pause made by Tinydial, but another app plays on this Mac.
    MacSound,
    /// Nothing plays.
    NothingPlays,
}

impl Reason {
    /// Tinydial takes the key.
    pub fn taken(self) -> bool {
        matches!(self, Reason::PlaysAway | Reason::SpotifyConnect | Reason::Resume)
    }

    fn text(self) -> &'static str {
        match self {
            Reason::Modifier => "a modifier is held",
            Reason::NoPlayer => "no player",
            Reason::PlaysAway => "the target plays away from this Mac",
            Reason::SpotifyConnect => "the Spotify app plays over Spotify Connect",
            Reason::SpotifyOnMac => "the Spotify app plays on this Mac",
            Reason::Resume => "resumes the player Tinydial paused",
            Reason::MacSound => "another app plays on this Mac",
            Reason::NothingPlays => "nothing plays",
        }
    }
}

/// What plays on this Mac (Core Audio), asked only when the choice needs it.
pub trait Sounds {
    /// The Spotify app sends sound to this Mac's output.
    fn spotify(&mut self) -> bool;
    /// Another app does (not Spotify, not Tinydial).
    fn other(&mut self) -> bool;
}

/// Who gets a key (SPEC §4 *Touches média du clavier*). `resume`: the time
/// of the pause made by Tinydial that ⏯ may resume, if still valid.
pub fn decide(key: MediaKey, modified: bool, route: &Route, resume: Option<Instant>, sounds: &mut impl Sounds) -> Reason {
    if modified {
        return Reason::Modifier;
    }
    let Some(place) = route.place else {
        return Reason::NoPlayer;
    };
    if route.playing {
        return match place {
            Place::Away => Reason::PlaysAway,
            Place::SpotifyApp if sounds.spotify() => Reason::SpotifyOnMac,
            Place::SpotifyApp => Reason::SpotifyConnect,
        };
    }
    if key == MediaKey::PlayPause && resume.is_some() {
        return if sounds.other() { Reason::MacSound } else { Reason::Resume };
    }
    Reason::NothingPlays
}

/// What to do with one event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// Keep it from the system.
    pub swallow: bool,
    /// The action to send to the player controller.
    pub action: Option<Action>,
    /// The choice made at this event (a key press), for the log.
    pub reason: Option<Reason>,
}

/// Keeps each held key's choice: its repeats and its release follow the
/// press, so that the system never gets half of a key.
#[derive(Debug, Default)]
pub struct Gate {
    taken: [Option<bool>; 6],
}

impl Gate {
    pub fn on_event(&mut self, event: KeyEvent, decide: impl FnOnce() -> Reason) -> Step {
        let slot = &mut self.taken[event.key.index()];
        let mut reason = None;
        let taken = match (event.down, event.repeat, *slot) {
            // A release, or a repeat, keeps the press's choice. Without one
            // (the tap started while the key was held), the system keeps it.
            (false, _, held) => {
                *slot = None;
                held.unwrap_or(false)
            }
            (true, true, Some(held)) => held,
            (true, true, None) => false,
            (true, false, _) => {
                let chosen = decide();
                reason = Some(chosen);
                *slot = Some(chosen.taken());
                chosen.taken()
            }
        };
        // The system repeats a held key; only Volume ± act again (SPEC §4).
        let acts = event.down && (!event.repeat || event.key.action().repeats());
        Step { swallow: taken, action: (taken && acts).then(|| event.key.action()), reason }
    }
}

/// The route, shared between the player controller (which writes it) and
/// the key handler (which reads it, and may wait for a newer one).
#[derive(Default)]
pub struct RouteCell {
    route: Mutex<Route>,
    changed: Condvar,
}

impl RouteCell {
    pub fn set(&self, route: Route) {
        *self.lock() = route;
        self.changed.notify_all();
    }

    pub fn get(&self) -> Route {
        *self.lock()
    }

    /// The route once it is read after `than`, or the route known after
    /// `timeout`.
    pub fn wait_newer(&self, than: Option<Instant>, timeout: Duration) -> Route {
        let guard = self.lock();
        let (guard, _) = self
            .changed
            .wait_timeout_while(guard, timeout, |route| route.read_at <= than)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }

    fn lock(&self) -> MutexGuard<'_, Route> {
        self.route.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where the keys' outcomes go: the player controller, and Core Audio.
pub trait Outlet: Sounds {
    fn send(&self, action: Action);
    /// Read the players again: the route is old.
    fn refresh(&self);
}

/// Turns the tap's events into choices and actions.
pub struct Handler<O> {
    route: Arc<RouteCell>,
    outlet: Mutex<O>,
    state: Mutex<HandlerState>,
}

#[derive(Default)]
struct HandlerState {
    gate: Gate,
    /// ⏯ went to the system while another app played: the pause made by
    /// Tinydial before this time no longer counts (something else played).
    resume_dropped: Option<Instant>,
}

impl<O: Outlet> Handler<O> {
    pub fn new(route: Arc<RouteCell>, outlet: O) -> Self {
        Self { route, outlet: Mutex::new(outlet), state: Mutex::new(HandlerState::default()) }
    }

    /// One `NX_SYSDEFINED` event of subtype 8: whether to keep it from the
    /// system. `modified`: Shift, Control, Option or Command is held.
    pub fn on_event(&self, data1: i64, modified: bool, now: Instant) -> bool {
        let Some(event) = decode(data1) else {
            return false;
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut outlet = self.outlet.lock().unwrap_or_else(PoisonError::into_inner);
        let dropped = state.resume_dropped;
        let mut waited = None;
        let step = state.gate.on_event(event, || {
            let (route, wait) = self.fresh_route(&*outlet, now);
            waited = wait;
            let resume = route.paused_by_tinydial.filter(|at| dropped.is_none_or(|d| *at > d));
            decide(event.key, modified, &route, resume, &mut *outlet)
        });
        if step.reason == Some(Reason::MacSound) {
            state.resume_dropped = Some(now);
        }
        if let Some(reason) = step.reason {
            let to = if reason.taken() { "Tinydial" } else { "the system" };
            let waited = waited.map(|ms| format!(", players read again: {ms} ms")).unwrap_or_default();
            info!("media key {}: {to}, {}{waited}", event.key.action(), reason.text());
        } else if event.down {
            debug!("media key {} repeated: {}", event.key.action(), if step.swallow { "Tinydial" } else { "the system" });
        }
        if let Some(action) = step.action {
            outlet.send(action);
        }
        step.swallow
    }

    /// The route, read again first when it is older than [`FRESH`]; and how
    /// long that took, in ms.
    fn fresh_route(&self, outlet: &O, now: Instant) -> (Route, Option<u128>) {
        let route = self.route.get();
        if route.read_at.is_some_and(|at| now.saturating_duration_since(at) <= FRESH) {
            return (route, None);
        }
        outlet.refresh();
        let started = Instant::now();
        let route = self.route.wait_newer(route.read_at, WAIT);
        (route, Some(started.elapsed().as_millis()))
    }
}

/// The media keys' permission, as Settings shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Permission {
    Granted,
    Missing,
    /// No permission on this system (Windows).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    None,
}

/// The first macOS whose System Settings list the permission under « Device
/// Control and Data Access » instead of « Accessibility » (seen on 27.2).
const DEVICE_CONTROL_SINCE: isize = 27;

/// Whether System Settings name the permission's list « Device Control and
/// Data Access » on macOS `major`.
fn names_device_control(major: isize) -> bool {
    major >= DEVICE_CONTROL_SINCE
}

/// Whether this Mac's System Settings name the list « Device Control and
/// Data Access » (Settings show the matching path).
pub fn device_control_list() -> bool {
    #[cfg(target_os = "macos")]
    return names_device_control(macos::major_version());
    #[cfg(not(target_os = "macos"))]
    false
}

/// The real outlet: the player controller and Core Audio.
struct AppOutlet {
    player: Player,
}

impl Sounds for AppOutlet {
    fn spotify(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        return macos::outputs().spotify;
        #[cfg(not(target_os = "macos"))]
        false
    }

    fn other(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        return macos::outputs().other;
        #[cfg(not(target_os = "macos"))]
        false
    }
}

impl Outlet for AppOutlet {
    fn send(&self, action: Action) {
        self.player.send_key(action);
    }

    fn refresh(&self) {
        self.player.refresh_route();
    }
}

/// The media keys (Tauri managed state).
pub struct MediaKeys {
    #[cfg(target_os = "macos")]
    tap: macos::Tap,
}

impl MediaKeys {
    /// Starts watching the keys if `enabled`. Call once, on the main thread.
    pub fn start(player: &Player, enabled: bool) -> Self {
        let handler = Handler::new(player.route(), AppOutlet { player: player.clone() });
        #[cfg(target_os = "macos")]
        {
            let player = player.clone();
            let tap = macos::Tap::start(
                move |data1, modified, now| handler.on_event(data1, modified, now),
                enabled,
                move |missing| player.media_keys_blocked(missing),
            );
            Self { tap }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (handler, enabled);
            Self {}
        }
    }

    /// The Settings switch. Turned on without the permission, asks for it.
    pub fn set_enabled(&self, enabled: bool) {
        info!("media keys turned {} from Settings", if enabled { "on" } else { "off" });
        #[cfg(target_os = "macos")]
        self.tap.set_enabled(enabled);
        if enabled && self.permission() == Permission::Missing {
            self.request();
        }
    }

    pub fn permission(&self) -> Permission {
        #[cfg(target_os = "macos")]
        return if macos::trusted() { Permission::Granted } else { Permission::Missing };
        #[cfg(not(target_os = "macos"))]
        Permission::None
    }

    /// Asks macOS for the permission (its prompt), at most once per launch,
    /// and opens the Accessibility page of System Settings (SPEC §7).
    pub fn request(&self) {
        #[cfg(target_os = "macos")]
        {
            self.tap.prompt();
            crate::open_with_default_app(crate::tray::ACCESSIBILITY_SETTINGS_URL.into());
        }
    }

    /// Check the permission again now (the menu opens, Settings come back to
    /// the front, macOS says the list changed).
    pub fn check(&self) {
        #[cfg(target_os = "macos")]
        self.tap.check();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `data1` of a key event: code, state (`0xA` down, `0xB` up), repeat.
    fn data1(code: i64, down: bool, repeat: bool) -> i64 {
        (code << 16) | (if down { 0xA00 } else { 0xB00 }) | i64::from(repeat)
    }

    #[test]
    fn decodes_the_keys_of_trial_3() {
        // As logged on the user's MacBook Air (G2, trial 3).
        let cases = [
            (16, MediaKey::PlayPause),
            (19, MediaKey::Next),
            (20, MediaKey::Previous),
            (7, MediaKey::Mute),
            (1, MediaKey::VolumeDown),
            (0, MediaKey::VolumeUp),
            // Other keyboards' ⏭ and ⏮.
            (17, MediaKey::Next),
            (18, MediaKey::Previous),
        ];
        for (code, key) in cases {
            assert_eq!(decode(data1(code, true, false)), Some(KeyEvent { key, down: true, repeat: false }), "{code}");
            assert_eq!(decode(data1(code, false, false)), Some(KeyEvent { key, down: false, repeat: false }), "{code}");
        }
        assert_eq!(
            decode(data1(0, true, true)),
            Some(KeyEvent { key: MediaKey::VolumeUp, down: true, repeat: true })
        );
    }

    #[test]
    fn ignores_the_other_keys_and_states() {
        // Brightness, keyboard backlight, eject, caps lock.
        for code in [2, 3, 21, 22, 14, 4] {
            assert_eq!(decode(data1(code, true, false)), None, "{code}");
        }
        assert_eq!(decode((16 << 16) | 0x0C00), None);
        // The trackpad's clicks come with subtype 7 and data1 = 1.
        assert_eq!(decode(1), None);
    }

    #[test]
    fn macos_27_renames_the_accessibility_list() {
        assert!(!names_device_control(26));
        assert!(names_device_control(27));
        assert!(names_device_control(28));
    }

    #[test]
    fn keys_map_to_the_actions() {
        let actions: Vec<Action> = MediaKey::ALL.iter().map(|k| k.action()).collect();
        assert_eq!(
            actions,
            [Action::PlayPause, Action::NextTrack, Action::PrevTrack, Action::Mute, Action::VolumeUp, Action::VolumeDown]
        );
    }

    /// Core Audio's answers, and whether they were asked.
    #[derive(Default)]
    struct FakeSounds {
        spotify: bool,
        other: bool,
        asked: Vec<&'static str>,
    }

    impl Sounds for FakeSounds {
        fn spotify(&mut self) -> bool {
            self.asked.push("spotify");
            self.spotify
        }
        fn other(&mut self) -> bool {
            self.asked.push("other");
            self.other
        }
    }

    fn route(place: Option<Place>, playing: bool) -> Route {
        Route { place, playing, ..Route::default() }
    }

    const ALL_KEYS: [MediaKey; 6] = MediaKey::ALL;

    #[test]
    fn a_player_away_from_the_mac_takes_every_key() {
        // A Sonos group plays (or an API device): Tinydial, without asking
        // Core Audio.
        for key in ALL_KEYS {
            let mut sounds = FakeSounds::default();
            assert_eq!(decide(key, false, &route(Some(Place::Away), true), None, &mut sounds), Reason::PlaysAway);
            assert!(sounds.asked.is_empty());
        }
    }

    #[test]
    fn the_spotify_app_takes_the_keys_only_over_spotify_connect() {
        for key in ALL_KEYS {
            let mut on_mac = FakeSounds { spotify: true, ..FakeSounds::default() };
            assert_eq!(decide(key, false, &route(Some(Place::SpotifyApp), true), None, &mut on_mac), Reason::SpotifyOnMac);
            let mut connect = FakeSounds::default();
            assert_eq!(decide(key, false, &route(Some(Place::SpotifyApp), true), None, &mut connect), Reason::SpotifyConnect);
            assert_eq!(connect.asked, ["spotify"]);
        }
    }

    #[test]
    fn nothing_playing_leaves_the_keys_to_the_system() {
        for place in [Some(Place::Away), Some(Place::SpotifyApp)] {
            for key in ALL_KEYS {
                let mut sounds = FakeSounds::default();
                assert_eq!(decide(key, false, &route(place, false), None, &mut sounds), Reason::NothingPlays);
                assert!(sounds.asked.is_empty());
            }
        }
        // No player at all: the system, without a bubble (SPEC §4).
        for key in ALL_KEYS {
            assert_eq!(decide(key, false, &route(None, false), None, &mut FakeSounds::default()), Reason::NoPlayer);
        }
    }

    #[test]
    fn play_pause_resumes_what_tinydial_paused_unless_the_mac_plays() {
        let at = Instant::now();
        let paused = route(Some(Place::Away), false);
        let mut quiet = FakeSounds::default();
        assert_eq!(decide(MediaKey::PlayPause, false, &paused, Some(at), &mut quiet), Reason::Resume);
        assert_eq!(quiet.asked, ["other"]);
        let mut video = FakeSounds { other: true, ..FakeSounds::default() };
        assert_eq!(decide(MediaKey::PlayPause, false, &paused, Some(at), &mut video), Reason::MacSound);
        // Only ⏯: the other keys go to the system.
        for key in [MediaKey::Next, MediaKey::Previous, MediaKey::Mute, MediaKey::VolumeUp, MediaKey::VolumeDown] {
            assert_eq!(decide(key, false, &paused, Some(at), &mut FakeSounds::default()), Reason::NothingPlays);
        }
    }

    #[test]
    fn a_modifier_leaves_the_key_to_the_system() {
        let playing = route(Some(Place::Away), true);
        for key in ALL_KEYS {
            assert_eq!(decide(key, true, &playing, None, &mut FakeSounds::default()), Reason::Modifier);
        }
    }

    fn event(key: MediaKey, down: bool, repeat: bool) -> KeyEvent {
        KeyEvent { key, down, repeat }
    }

    #[test]
    fn a_held_volume_key_follows_its_press() {
        let mut gate = Gate::default();
        let press = gate.on_event(event(MediaKey::VolumeUp, true, false), || Reason::PlaysAway);
        assert_eq!(press, Step { swallow: true, action: Some(Action::VolumeUp), reason: Some(Reason::PlaysAway) });
        // The repeats act again, without a new choice (it would be refused).
        for _ in 0..3 {
            let repeat = gate.on_event(event(MediaKey::VolumeUp, true, true), || unreachable!());
            assert_eq!(repeat, Step { swallow: true, action: Some(Action::VolumeUp), reason: None });
        }
        let up = gate.on_event(event(MediaKey::VolumeUp, false, false), || unreachable!());
        assert_eq!(up, Step { swallow: true, action: None, reason: None });

        // Passed at the press: passed until the release.
        let press = gate.on_event(event(MediaKey::VolumeDown, true, false), || Reason::NothingPlays);
        assert_eq!(press, Step { swallow: false, action: None, reason: Some(Reason::NothingPlays) });
        assert!(!gate.on_event(event(MediaKey::VolumeDown, true, true), || unreachable!()).swallow);
        assert!(!gate.on_event(event(MediaKey::VolumeDown, false, false), || unreachable!()).swallow);
    }

    #[test]
    fn only_volume_acts_again_while_held() {
        let mut gate = Gate::default();
        for key in [MediaKey::PlayPause, MediaKey::Next, MediaKey::Previous, MediaKey::Mute] {
            assert_eq!(gate.on_event(event(key, true, false), || Reason::PlaysAway).action, Some(key.action()));
            let repeat = gate.on_event(event(key, true, true), || unreachable!());
            assert_eq!((repeat.swallow, repeat.action), (true, None), "{key:?}");
            gate.on_event(event(key, false, false), || unreachable!());
        }
    }

    #[test]
    fn a_key_held_before_the_tap_stays_with_the_system() {
        let mut gate = Gate::default();
        assert!(!gate.on_event(event(MediaKey::VolumeUp, true, true), || unreachable!()).swallow);
        assert!(!gate.on_event(event(MediaKey::VolumeUp, false, false), || unreachable!()).swallow);
    }

    #[test]
    fn route_cell_waits_for_a_newer_read() {
        let cell = Arc::new(RouteCell::default());
        let old = Instant::now();
        cell.set(Route { read_at: Some(old), ..Route::default() });
        // Nothing newer: the known route, after the timeout.
        assert_eq!(cell.wait_newer(Some(old), Duration::from_millis(10)).read_at, Some(old));

        let writer = Arc::clone(&cell);
        let newer = old + Duration::from_secs(1);
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            writer.set(Route { place: Some(Place::Away), playing: true, read_at: Some(newer), ..Route::default() });
        });
        let route = cell.wait_newer(Some(old), Duration::from_secs(5));
        assert_eq!((route.place, route.read_at), (Some(Place::Away), Some(newer)));
        thread.join().unwrap();
    }

    /// An outlet that records what it was asked, with a route cell it can
    /// fill when asked to refresh.
    struct FakeOutlet {
        sounds: FakeSounds,
        sent: Arc<Mutex<Vec<Action>>>,
        refreshed: Arc<Mutex<usize>>,
        on_refresh: Option<(Arc<RouteCell>, Route)>,
    }

    impl Sounds for FakeOutlet {
        fn spotify(&mut self) -> bool {
            self.sounds.spotify()
        }
        fn other(&mut self) -> bool {
            self.sounds.other()
        }
    }

    impl Outlet for FakeOutlet {
        fn send(&self, action: Action) {
            self.sent.lock().unwrap().push(action);
        }
        fn refresh(&self) {
            *self.refreshed.lock().unwrap() += 1;
            if let Some((cell, route)) = &self.on_refresh {
                cell.set(*route);
            }
        }
    }

    struct Fixture {
        handler: Handler<FakeOutlet>,
        cell: Arc<RouteCell>,
        sent: Arc<Mutex<Vec<Action>>>,
        refreshed: Arc<Mutex<usize>>,
    }

    fn fixture(sounds: FakeSounds, on_refresh: Option<Route>) -> Fixture {
        let cell = Arc::new(RouteCell::default());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let refreshed = Arc::new(Mutex::new(0));
        let outlet = FakeOutlet {
            sounds,
            sent: Arc::clone(&sent),
            refreshed: Arc::clone(&refreshed),
            on_refresh: on_refresh.map(|route| (Arc::clone(&cell), route)),
        };
        Fixture { handler: Handler::new(Arc::clone(&cell), outlet), cell, sent, refreshed }
    }

    #[test]
    fn a_fresh_route_decides_at_once() {
        let f = fixture(FakeSounds::default(), None);
        let now = Instant::now();
        f.cell.set(Route { place: Some(Place::Away), playing: true, read_at: Some(now), ..Route::default() });
        assert!(f.handler.on_event(data1(0, true, false), false, now + Duration::from_millis(500)));
        assert!(f.handler.on_event(data1(0, true, true), false, now + Duration::from_millis(1000)));
        assert!(f.handler.on_event(data1(0, false, false), false, now + Duration::from_millis(1100)));
        assert_eq!(*f.sent.lock().unwrap(), [Action::VolumeUp, Action::VolumeUp]);
        assert_eq!(*f.refreshed.lock().unwrap(), 0);
        // A brightness key, or anything else: untouched.
        assert!(!f.handler.on_event(data1(2, true, false), false, now));
    }

    #[test]
    fn an_old_route_is_read_again_before_deciding() {
        // The players were read 10 s ago, nothing played; since then a Sonos
        // was started from a phone: the read made at the key press says so.
        let read = Instant::now();
        let now = read + Duration::from_secs(10);
        let fresh = Route { place: Some(Place::Away), playing: true, read_at: Some(now), ..Route::default() };
        let f = fixture(FakeSounds::default(), Some(fresh));
        f.cell.set(Route { place: Some(Place::Away), playing: false, read_at: Some(read), ..Route::default() });
        assert!(f.handler.on_event(data1(16, true, false), false, now));
        assert_eq!(*f.refreshed.lock().unwrap(), 1);
        assert_eq!(*f.sent.lock().unwrap(), [Action::PlayPause]);
    }

    #[test]
    fn without_an_answer_the_known_route_decides() {
        let read = Instant::now();
        let f = fixture(FakeSounds::default(), None);
        f.cell.set(Route { place: Some(Place::Away), playing: false, read_at: Some(read), ..Route::default() });
        let started = Instant::now();
        assert!(!f.handler.on_event(data1(0, true, false), false, read + Duration::from_secs(10)));
        assert!(started.elapsed() >= WAIT);
        assert!(f.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn mac_sound_ends_the_resume_exception() {
        let now = Instant::now();
        let paused = Route {
            place: Some(Place::Away),
            playing: false,
            paused_by_tinydial: Some(now),
            read_at: Some(now),
        };
        // A video plays on the Mac: ⏯ pauses it (the system)…
        let f = fixture(FakeSounds { other: true, ..FakeSounds::default() }, None);
        f.cell.set(paused);
        assert!(!f.handler.on_event(data1(16, true, false), false, now));
        assert!(!f.handler.on_event(data1(16, false, false), false, now));
        // … and the next ⏯ resumes the video, not the Sonos, even once the
        // Mac is silent.
        f.handler.outlet.lock().unwrap().sounds.other = false;
        assert!(!f.handler.on_event(data1(16, true, false), false, now + Duration::from_millis(500)));
        assert!(f.sent.lock().unwrap().is_empty());
        // A newer pause made by Tinydial counts again.
        let later = now + Duration::from_secs(1);
        f.cell.set(Route { paused_by_tinydial: Some(later), read_at: Some(later), ..paused });
        f.handler.on_event(data1(16, false, false), false, later);
        assert!(f.handler.on_event(data1(16, true, false), false, later));
        assert_eq!(*f.sent.lock().unwrap(), [Action::PlayPause]);
    }
}
