//! The Spotify desktop app on macOS, driven by Apple Events (SPEC.md §4,
//! "App Spotify locale"). It also drives the device the app plays on through
//! Spotify Connect (Sonos, Google Cast…): Spotify relays the commands.
//!
//! # API
//! Synchronous functions, to be called from the command queue's worker
//! thread. Each blocks for its Apple Events (~17 ms each locally: Spotify
//! answers once per frame; at most [`EVENT_TIMEOUT`] when Spotify hangs), so
//! never call them on the main thread. Calls are serialized by a lock, and
//! each one is logged with its duration.
//!
//! # Apple Events rather than AppleScript
//! The events are those AppleScript would send for Spotify's dictionary
//! (`Spotify.sdef`), built and sent with `NSAppleEventDescriptor`. Measured
//! with `NSAppleScript` on a background thread (28/11/2026): some replies
//! only arrive through the main thread's run loop, so calls timed out (3 s)
//! while the main thread was busy, and came ~0.5 s or ~1 s late while it ran;
//! scripts running on two threads at once also failed (-1708, -1751). On the
//! main thread `NSAppleScript` was fine, but it would freeze the OSD during
//! each call (~400 ms when relayed over Spotify Connect). Events sent
//! directly from a background thread get their replies there: 24/24 in
//! ~17 ms, no timeout. There is no script to compile either.
//!
//! # Spotify is never launched
//! Every call first looks Spotify up with `NSRunningApplication` (bundle id
//! `com.spotify.client`); if it is not running, the call returns
//! [`SpotifyError::NotRunning`] and sends nothing. Events are addressed to
//! Spotify's process id, so even if it quits in between they cannot launch
//! it (unlike `tell application "Spotify"`).
//!
//! # Volume
//! - Spotify's defect: setting the volume to N reads back N − 1 (except
//!   100), so [`set_volume`] writes N + 1, capped at 100 (a target of 99 thus
//!   reads back 100).
//! - A read right after a write can return an intermediate value: [`volume`]
//!   waits until [`REREAD_DELAY`] has passed since the last write, and
//!   [`state`] flags its volume with [`PlayerState::volume_settling`].
//!
//! # Shuffle and repeat
//! A write lands at once, but Spotify reads back the old value for a while:
//! 120 to 250 ms, sometimes more than 300 ms (measured in G1, 03/12/2026).
//! For [`SETTING_AUTHORITY`] after a write, [`setting`] gives the value
//! written instead of reading it: a second press right after the first
//! switches back, and the menu does not show the old value.

mod apple_events;

use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use objc2::rc::{autoreleasepool, Retained};
use objc2_foundation::NSAppleEventDescriptor;
use tracing::{debug, info, warn};

use crate::messages::Text;
use apple_events::{four_cc, four_cc_text, AeError, App, FourCc};

pub(crate) const SPOTIFY_BUNDLE_ID: &str = "com.spotify.client";
/// Bound on each Apple Event, instead of Apple's 2 min default, so that a
/// hung Spotify cannot block the command queue for long.
pub const EVENT_TIMEOUT: Duration = Duration::from_secs(3);
/// Minimum delay between a volume write and a volume read (SPEC §4).
pub const REREAD_DELAY: Duration = Duration::from_millis(300);

/// Codes from Spotify's dictionary (`Spotify.app/Contents/Resources/Spotify.sdef`).
mod code {
    use super::{four_cc, FourCc};

    pub const PLAYER_STATE: FourCc = four_cc(b"pPlS");
    pub const SOUND_VOLUME: FourCc = four_cc(b"pVol");
    pub const PLAYER_POSITION: FourCc = four_cc(b"pPos");
    pub const CURRENT_TRACK: FourCc = four_cc(b"pTrk");
    pub const NAME: FourCc = four_cc(b"pnam");
    pub const ARTIST: FourCc = four_cc(b"pArt");
    pub const ID: FourCc = four_cc(b"ID  ");
    /// `shuffling` and `repeating`, booleans (G1). No « repeat one » in the
    /// dictionary; `shuffling enabled` and `repeating enabled` share one
    /// code (`pReE`) and are not used.
    pub const SHUFFLING: FourCc = four_cc(b"pShu");
    pub const REPEATING: FourCc = four_cc(b"pRep");

    pub const PLAYING: FourCc = four_cc(b"kPSP");
    pub const PAUSED: FourCc = four_cc(b"kPSp");
    pub const STOPPED: FourCc = four_cc(b"kPSS");

    pub const SUITE: FourCc = four_cc(b"spfy");
    pub const PLAY_PAUSE: FourCc = four_cc(b"PlPs");
    pub const NEXT_TRACK: FourCc = four_cc(b"Next");
    pub const PREVIOUS_TRACK: FourCc = four_cc(b"Prev");
}

/// errAEEventNotPermitted: the user refused the Automation permission.
const ERR_NOT_PERMITTED: i64 = -1743;
/// errAEEventWouldRequireUserConsent: the permission was never granted.
const ERR_WOULD_REQUIRE_CONSENT: i64 = -1744;
/// procNotFound: no process with Spotify's pid any more.
const ERR_PROC_NOT_FOUND: i64 = -600;
/// connectionInvalid: the process went away during the call.
const ERR_CONNECTION_INVALID: i64 = -609;
/// errAETimeout.
const ERR_TIMEOUT: i64 = -1712;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerState {
    pub playback: Playback,
    /// Spotify's `sound volume`, 0–100.
    pub volume: u8,
    /// The volume was read less than [`REREAD_DELAY`] after a write, so it may
    /// be an intermediate value.
    pub volume_settling: bool,
    /// Position in the current track; absent when Spotify cannot tell.
    pub position: Option<Duration>,
    /// Current track; absent when no track is loaded (may also be absent
    /// during an ad or a transition).
    pub title: Option<String>,
    pub artist: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpotifyError {
    /// Spotify is not running: nothing was sent.
    NotRunning,
    /// The Automation permission was refused (or never granted). Detail for the log.
    PermissionDenied(String),
    /// Anything else: timeout, unexpected reply… Detail for the log.
    NotResponding(String),
}

impl SpotifyError {
    /// Text for the OSD, in the app's language.
    pub fn user_message(&self) -> &'static str {
        match self {
            Self::NotRunning => Text::SpotifyNotRunning.get(),
            Self::PermissionDenied(_) => Text::SpotifyNotPermitted.get(),
            Self::NotResponding(_) => Text::SpotifyNotResponding.get(),
        }
    }

    fn from_apple_event(error: AeError) -> Self {
        let detail = format!("Apple Event error {}: {}", error.code, error.message);
        match error.code {
            ERR_NOT_PERMITTED | ERR_WOULD_REQUIRE_CONSENT => Self::PermissionDenied(detail),
            ERR_PROC_NOT_FOUND => Self::NotRunning,
            _ => Self::NotResponding(detail),
        }
    }
}

/// The detail, for the log.
impl fmt::Display for SpotifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => f.write_str("Spotify is not running, nothing sent"),
            Self::PermissionDenied(detail) => write!(f, "Automation permission denied ({detail})"),
            Self::NotResponding(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for SpotifyError {}

/// Whether Spotify is running (`NSRunningApplication`). Sends nothing.
pub fn is_running() -> bool {
    autoreleasepool(|_| apple_events::running_pid(SPOTIFY_BUNDLE_ID).is_some())
}

/// The Automation permission to control Spotify, as Settings show it
/// (SPEC §7 *Lecteurs*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Automation {
    Granted,
    /// Refused (`-1743`): only System Settings can change it.
    Denied,
    /// macOS will ask at the first command.
    NotAsked,
    Unknown,
}

/// The Automation permission, read without asking and without sending
/// anything to Spotify; `None` when Spotify is not running (macOS cannot
/// tell then).
pub fn automation() -> Option<Automation> {
    let pid = autoreleasepool(|_| apple_events::running_pid(SPOTIFY_BUNDLE_ID))?;
    Some(match apple_events::automation_permission(pid) {
        0 => Automation::Granted,
        -1743 => Automation::Denied,
        -1744 => Automation::NotAsked,
        -600 => return None,
        _ => Automation::Unknown,
    })
}

/// Position and current track, without the player state and the volume.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    /// Position in the current track; absent when Spotify cannot tell.
    pub position: Option<Duration>,
    /// Current track; absent when no track is loaded (or during an ad).
    pub title: Option<String>,
    pub artist: Option<String>,
}

/// Player state, volume, position and current track (5 Apple Events).
pub fn state() -> Result<PlayerState, SpotifyError> {
    let start = Instant::now();
    let result = with_spotify(|spotify, last_write| {
        let volume_settling = reread_wait(*last_write, Instant::now()).is_some();
        let playback = read_playback(spotify)?;
        let volume = clamp_volume(int_value(&spotify.get(&[code::SOUND_VOLUME]))?);
        let NowPlaying { position, title, artist } = read_now_playing(spotify)?;
        Ok(PlayerState { playback, volume, volume_settling, position, title, artist })
    });
    match &result {
        Ok(state) => debug!(
            "spotify app: state {:?}, volume {}{} in {} ms",
            state.playback,
            state.volume,
            if state.volume_settling { " (settling)" } else { "" },
            start.elapsed().as_millis()
        ),
        Err(e) => log_failure("state", e, start),
    }
    result
}

/// The player state alone (1 Apple Event): enough to choose the target of a
/// command (SPEC §1) or to know what play/pause will do.
pub fn playback() -> Result<Playback, SpotifyError> {
    let start = Instant::now();
    let result = with_spotify(|spotify, _| read_playback(spotify));
    match &result {
        Ok(playback) => debug!(
            "spotify app: player state {playback:?} in {} ms",
            start.elapsed().as_millis()
        ),
        Err(e) => log_failure("player state", e, start),
    }
    result
}

/// Position and current track (3 Apple Events): read around Next and
/// Previous, to show the new title once it changes.
pub fn now_playing() -> Result<NowPlaying, SpotifyError> {
    let start = Instant::now();
    let result = with_spotify(|spotify, _| read_now_playing(spotify));
    match &result {
        Ok(now) => debug!(
            "spotify app: now playing {:?} – {:?} at {:?} in {} ms",
            now.title,
            now.artist,
            now.position,
            start.elapsed().as_millis()
        ),
        Err(e) => log_failure("now playing", e, start),
    }
    result
}

/// The current track's Spotify URI, `id of current track` (1 Apple Event):
/// `spotify:track:…`, `spotify:episode:…`, `spotify:local:…`; `None` when no
/// track is loaded. Tells whether the app drives a given Sonos over Spotify
/// Connect (SPEC §1, rule 5).
pub fn track_id() -> Result<Option<String>, SpotifyError> {
    let start = Instant::now();
    let result = with_spotify(|spotify, _| {
        Ok(optional(spotify.get(&[code::CURRENT_TRACK, code::ID]))?.and_then(text))
    });
    match &result {
        Ok(id) => debug!("spotify app: track id {id:?} in {} ms", start.elapsed().as_millis()),
        Err(e) => log_failure("track id", e, start),
    }
    result
}

/// Spotify's volume, 0–100. Waits until [`REREAD_DELAY`] has passed since the
/// last write.
pub fn volume() -> Result<u8, SpotifyError> {
    let start = Instant::now();
    let result = with_spotify(|spotify, last_write| {
        if let Some(wait) = reread_wait(*last_write, Instant::now()) {
            debug!("spotify app: waiting {} ms before reading the volume", wait.as_millis());
            thread::sleep(wait);
        }
        Ok(clamp_volume(int_value(&spotify.get(&[code::SOUND_VOLUME]))?))
    });
    match &result {
        Ok(volume) => debug!("spotify app: volume {volume} in {} ms", start.elapsed().as_millis()),
        Err(e) => log_failure("volume", e, start),
    }
    result
}

/// Sets Spotify's volume to `target` (capped at 100), working around the
/// N − 1 defect.
pub fn set_volume(target: u8) -> Result<(), SpotifyError> {
    let start = Instant::now();
    let target = target.min(100);
    let sent = volume_to_send(target);
    let result = with_spotify(|spotify, last_write| {
        let value = NSAppleEventDescriptor::descriptorWithInt32(i32::from(sent));
        let result = spotify.set(&[code::SOUND_VOLUME], &value);
        // Even a failed write (a timeout) may land: wait before re-reading.
        *last_write = Some(Instant::now());
        result.map_err(SpotifyError::from_apple_event)
    });
    log_command(&format!("set volume {target} (sent {sent})"), &result, start);
    result
}

/// Shuffle or repeat, Spotify's two boolean settings (SPEC §4 *Couper le
/// son, lecture aléatoire et répétition*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Shuffling,
    Repeating,
}

impl Setting {
    fn index(self) -> usize {
        match self {
            Setting::Shuffling => 0,
            Setting::Repeating => 1,
        }
    }

    fn code(self) -> FourCc {
        match self {
            Setting::Shuffling => code::SHUFFLING,
            Setting::Repeating => code::REPEATING,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Setting::Shuffling => "shuffling",
            Setting::Repeating => "repeating",
        }
    }
}

/// Whether Spotify shuffles, or repeats (the playlist or album). Right
/// after a write, the value written ([`SETTING_AUTHORITY`]).
pub fn setting(setting: Setting) -> Result<bool, SpotifyError> {
    let start = Instant::now();
    let written = LAST_SETTING_WRITE.lock().unwrap_or_else(PoisonError::into_inner)[setting.index()];
    if let (Some(value), Some((_, at))) = (recent_write(written, start), written) {
        if is_running() {
            let ago = start.saturating_duration_since(at).as_millis();
            debug!("spotify app: {} {value} (written {ago} ms ago, not read)", setting.name());
            return Ok(value);
        }
    }
    let result = with_spotify(|spotify, _| bool_value(&spotify.get(&[setting.code()])));
    match &result {
        Ok(on) => debug!("spotify app: {} {on} in {} ms", setting.name(), start.elapsed().as_millis()),
        Err(e) => log_failure(setting.name(), e, start),
    }
    result
}

/// Whether Tinydial can read and change `setting`: both, on macOS.
pub fn can_change(_setting: Setting) -> bool {
    true
}

/// Turns shuffle or repeat on or off.
pub fn set_setting(setting: Setting, on: bool) -> Result<(), SpotifyError> {
    let start = Instant::now();
    let result = with_spotify(|spotify, _| {
        let value = NSAppleEventDescriptor::descriptorWithBoolean(u8::from(on));
        spotify.set(&[setting.code()], &value).map_err(SpotifyError::from_apple_event)
    });
    let mut written = LAST_SETTING_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    written[setting.index()] = result.is_ok().then(|| (on, Instant::now()));
    log_command(&format!("set {} {on}", setting.name()), &result, start);
    result
}

/// Toggles play/pause.
pub fn play_pause() -> Result<(), SpotifyError> {
    command("play/pause", code::PLAY_PAUSE)
}

/// Next track.
pub fn next() -> Result<(), SpotifyError> {
    command("next", code::NEXT_TRACK)
}

/// Previous track, or back to the start of the track after ~3 s of play
/// (Spotify's own behaviour).
pub fn previous() -> Result<(), SpotifyError> {
    command("previous", code::PREVIOUS_TRACK)
}

fn command(action: &str, id: FourCc) -> Result<(), SpotifyError> {
    let start = Instant::now();
    let result = with_spotify(|spotify, _| {
        spotify.command(code::SUITE, id).map_err(SpotifyError::from_apple_event)
    });
    log_command(action, &result, start);
    result
}

/// After writing shuffle or repeat, the value written stands for this long
/// (see the module docs).
pub const SETTING_AUTHORITY: Duration = Duration::from_secs(2);

/// The last value written to each [`Setting`], and when.
static LAST_SETTING_WRITE: Mutex<[Option<(bool, Instant)>; 2]> = Mutex::new([None, None]);

/// The value written less than [`SETTING_AUTHORITY`] ago, if any.
fn recent_write(written: Option<(bool, Instant)>, now: Instant) -> Option<bool> {
    let (value, at) = written?;
    (now.saturating_duration_since(at) < SETTING_AUTHORITY).then_some(value)
}

/// End of the last volume write; the lock also serializes calls.
static LAST_VOLUME_WRITE: Mutex<Option<Instant>> = Mutex::new(None);

/// Runs `f` with Spotify addressed by its process id, or returns
/// [`SpotifyError::NotRunning`] without sending anything.
fn with_spotify<T>(
    f: impl FnOnce(&App, &mut Option<Instant>) -> Result<T, SpotifyError>,
) -> Result<T, SpotifyError> {
    let mut last_write = LAST_VOLUME_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    autoreleasepool(|_| {
        guarded(apple_events::running_pid(SPOTIFY_BUNDLE_ID), |pid| {
            f(&App::new(pid, EVENT_TIMEOUT), &mut last_write)
        })
    })
}

/// Runs `send` only if Spotify has a process id; nothing is sent otherwise.
fn guarded<T>(
    pid: Option<i32>,
    send: impl FnOnce(i32) -> Result<T, SpotifyError>,
) -> Result<T, SpotifyError> {
    match pid {
        Some(pid) => send(pid),
        None => Err(SpotifyError::NotRunning),
    }
}

fn log_command(action: &str, result: &Result<(), SpotifyError>, start: Instant) {
    match result {
        Ok(()) => info!("spotify app: {action} ok in {} ms", start.elapsed().as_millis()),
        Err(e) => log_failure(action, e, start),
    }
}

fn log_failure(action: &str, error: &SpotifyError, start: Instant) {
    let ms = start.elapsed().as_millis();
    match error {
        SpotifyError::NotRunning => info!("spotify app: {action}: {error} ({ms} ms)"),
        _ => warn!("spotify app: {action} failed in {ms} ms: {error}"),
    }
}

type Reply = Result<Retained<NSAppleEventDescriptor>, AeError>;

fn read_playback(spotify: &App) -> Result<Playback, SpotifyError> {
    playback_from_code(enum_value(&spotify.get(&[code::PLAYER_STATE]))?).map_err(SpotifyError::NotResponding)
}

fn read_now_playing(spotify: &App) -> Result<NowPlaying, SpotifyError> {
    let position = optional(spotify.get(&[code::PLAYER_POSITION]))?
        .and_then(|value| apple_events::coerce(&value, apple_events::TYPE_IEEE64))
        .and_then(|value| position_from_secs(value.doubleValue()));
    let title = optional(spotify.get(&[code::CURRENT_TRACK, code::NAME]))?.and_then(text);
    let artist = optional(spotify.get(&[code::CURRENT_TRACK, code::ARTIST]))?.and_then(text);
    Ok(NowPlaying { position, title, artist })
}

/// A property Spotify may be unable to give (no track loaded…): its errors
/// mean "absent", except those that say Spotify cannot be reached.
fn optional(reply: Reply) -> Result<Option<Retained<NSAppleEventDescriptor>>, SpotifyError> {
    match reply {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_unreachable(error.code) => Err(SpotifyError::from_apple_event(error)),
        Err(error) => {
            debug!("spotify app: property absent ({}: {})", error.code, error.message);
            Ok(None)
        }
    }
}

fn is_unreachable(code: i64) -> bool {
    matches!(
        code,
        ERR_NOT_PERMITTED | ERR_WOULD_REQUIRE_CONSENT | ERR_PROC_NOT_FOUND | ERR_CONNECTION_INVALID | ERR_TIMEOUT
    )
}

fn int_value(reply: &Reply) -> Result<i32, SpotifyError> {
    let value = reply.as_ref().map_err(|e| SpotifyError::from_apple_event(e.clone()))?;
    apple_events::coerce(value, apple_events::TYPE_SINT32)
        .map(|number| number.int32Value())
        .ok_or_else(|| SpotifyError::NotResponding(format!("not an integer: {value:?}")))
}

fn bool_value(reply: &Reply) -> Result<bool, SpotifyError> {
    let value = reply.as_ref().map_err(|e| SpotifyError::from_apple_event(e.clone()))?;
    apple_events::coerce(value, apple_events::TYPE_BOOLEAN)
        .map(|flag| flag.booleanValue() != 0)
        .ok_or_else(|| SpotifyError::NotResponding(format!("not a boolean: {value:?}")))
}

fn enum_value(reply: &Reply) -> Result<FourCc, SpotifyError> {
    let value = reply.as_ref().map_err(|e| SpotifyError::from_apple_event(e.clone()))?;
    apple_events::coerce(value, apple_events::TYPE_ENUMERATED)
        .map(|constant| constant.enumCodeValue())
        .ok_or_else(|| SpotifyError::NotResponding(format!("not a constant: {value:?}")))
}

fn text(value: Retained<NSAppleEventDescriptor>) -> Option<String> {
    value.stringValue().map(|text| text.to_string()).filter(|text| !text.is_empty())
}

fn playback_from_code(code: FourCc) -> Result<Playback, String> {
    match code {
        code::PLAYING => Ok(Playback::Playing),
        code::PAUSED => Ok(Playback::Paused),
        code::STOPPED => Ok(Playback::Stopped),
        other => Err(format!("unexpected player state {:?}", four_cc_text(other))),
    }
}

fn clamp_volume(volume: i32) -> u8 {
    volume.clamp(0, 100) as u8
}

fn position_from_secs(secs: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(secs).ok()
}

/// The volume to write so that Spotify reads back `target`: N + 1, capped at
/// 100 (writing 100 reads back 100).
pub fn volume_to_send(target: u8) -> u8 {
    target.saturating_add(1).min(100)
}

/// How long to wait before reading the volume, if the last write is recent.
fn reread_wait(last_write: Option<Instant>, now: Instant) -> Option<Duration> {
    let elapsed = now.saturating_duration_since(last_write?);
    REREAD_DELAY.checked_sub(elapsed).filter(|wait| !wait.is_zero())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn writes_one_more_than_the_target() {
        assert_eq!(volume_to_send(0), 1);
        assert_eq!(volume_to_send(45), 46);
        assert_eq!(volume_to_send(98), 99);
    }

    #[test]
    fn caps_the_written_volume_at_100() {
        assert_eq!(volume_to_send(99), 100);
        assert_eq!(volume_to_send(100), 100);
        assert_eq!(volume_to_send(255), 100);
    }

    #[test]
    fn reads_the_player_state_constants() {
        assert_eq!(playback_from_code(four_cc(b"kPSP")), Ok(Playback::Playing));
        assert_eq!(playback_from_code(four_cc(b"kPSp")), Ok(Playback::Paused));
        assert_eq!(playback_from_code(four_cc(b"kPSS")), Ok(Playback::Stopped));
        let error = playback_from_code(four_cc(b"kPSx")).unwrap_err();
        assert!(error.contains("kPSx"), "{error}");
    }

    #[test]
    fn clamps_the_volume() {
        assert_eq!(clamp_volume(46), 46);
        assert_eq!(clamp_volume(120), 100);
        assert_eq!(clamp_volume(-3), 0);
    }

    #[test]
    fn keeps_only_valid_positions() {
        assert_eq!(position_from_secs(83.5), Some(Duration::from_millis(83_500)));
        assert_eq!(position_from_secs(0.0), Some(Duration::ZERO));
        assert_eq!(position_from_secs(-1.0), None);
        assert_eq!(position_from_secs(f64::NAN), None);
    }

    #[test]
    fn a_recent_setting_write_stands_for_two_seconds() {
        let t0 = Instant::now();
        assert_eq!(recent_write(None, t0), None);
        assert_eq!(recent_write(Some((false, t0)), t0 + Duration::from_millis(300)), Some(false));
        assert_eq!(recent_write(Some((true, t0)), t0 + Duration::from_millis(1999)), Some(true));
        assert_eq!(recent_write(Some((true, t0)), t0 + SETTING_AUTHORITY), None);
    }

    #[test]
    fn waits_for_the_rest_of_the_reread_delay() {
        let now = Instant::now();
        assert_eq!(reread_wait(None, now), None);
        let written = now - Duration::from_millis(100);
        assert_eq!(reread_wait(Some(written), now), Some(Duration::from_millis(200)));
        assert_eq!(reread_wait(Some(now - REREAD_DELAY), now), None);
        assert_eq!(reread_wait(Some(now - Duration::from_secs(5)), now), None);
    }

    fn ae_error(code: i64) -> AeError {
        AeError { code, message: "message".into() }
    }

    #[test]
    fn maps_the_permission_errors() {
        for code in [-1743, -1744] {
            let error = SpotifyError::from_apple_event(ae_error(code));
            assert!(matches!(error, SpotifyError::PermissionDenied(_)), "{code}: {error:?}");
            assert_eq!(error.user_message(), "Tinydial n'est pas autorisé à piloter Spotify : voir son menu");
            assert!(error.to_string().contains(&code.to_string()));
        }
    }

    #[test]
    fn maps_not_running() {
        let error = SpotifyError::from_apple_event(ae_error(-600));
        assert_eq!(error, SpotifyError::NotRunning);
        assert_eq!(error.user_message(), "Spotify n'est pas lancé");
    }

    #[test]
    fn maps_any_other_error_to_not_responding() {
        for code in [-1712, -609, -1728, -10000, 0] {
            let error = SpotifyError::from_apple_event(ae_error(code));
            assert!(matches!(error, SpotifyError::NotResponding(_)), "{code}: {error:?}");
            assert_eq!(error.user_message(), "Spotify ne répond pas");
            assert!(error.to_string().contains("message"));
        }
    }

    #[test]
    fn an_absent_property_is_not_an_error_unless_spotify_is_unreachable() {
        assert_eq!(optional(Err(ae_error(-1728))), Ok(None)); // errAENoSuchObject
        assert_eq!(optional(Err(ae_error(-10000))), Ok(None)); // errAEEventFailed
        for code in [-1743, -1744, -600, -609, -1712] {
            assert!(optional(Err(ae_error(code))).is_err(), "{code}");
        }
    }

    #[test]
    fn sends_nothing_when_spotify_is_not_running() {
        let sent = Cell::new(false);
        let result = guarded(None, |_| {
            sent.set(true);
            Ok(())
        });
        assert_eq!(result, Err(SpotifyError::NotRunning));
        assert!(!sent.get());

        assert_eq!(guarded(Some(42), |pid| Ok(pid + 1)), Ok(43));
    }
}
