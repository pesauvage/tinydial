//! The Spotify desktop app on Windows (SPEC.md §4, « App Spotify locale »,
//! Windows): play/pause, next, previous, the playback state and the title
//! through Windows' media controls (SMTC,
//! `GlobalSystemMediaTransportControlsSessionManager`); the volume is
//! Spotify's own in Windows' volume mixer (`ISimpleAudioVolume`), distinct
//! from the slider inside Spotify.
//!
//! The same functions as `spotify_mac`, so that the player and the
//! `--spotify-cli` tool use either one.
//!
//! # API
//! Synchronous functions, to be called from the command queue's worker
//! thread (never the main thread): each waits for Windows, at most
//! [`CALL_TIMEOUT`]. Calls are serialized by a lock and logged with their
//! duration. The thread joins COM's multithreaded apartment on first use.
//!
//! # Spotify is never launched
//! Spotify counts as running when it has a media session (it registers one
//! once it has played something). Nothing here can start it.
//!
//! # To check on a PC (SPEC §9, C2)
//! Written on a Mac and compiled for Windows, not tested yet: what
//! « Previous » does, the session while Spotify plays on another device
//! (Spotify Connect), Spotify closed, and the mixer's volume in that case.
//! See `.claude/windows-test-brief.md`.

mod mixer;
mod smtc;

pub use smtc::{watch_sessions, SessionEvent};

use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tracing::{debug, info, warn};

use crate::messages::Text;

/// Bound on each call to Windows, so that a hung Spotify cannot block the
/// command queue for long (as with Apple Events on macOS).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(3);
/// The mixer applies a volume at once: no wait before reading it back (to
/// check on a PC; macOS needs 300 ms).
pub const REREAD_DELAY: Duration = Duration::ZERO;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerState {
    pub playback: Playback,
    /// Spotify's volume in the mixer, 0–100.
    pub volume: u8,
    /// Always false: the mixer has no intermediate values.
    pub volume_settling: bool,
    /// Position in the current track; absent when Spotify does not say.
    pub position: Option<Duration>,
    pub title: Option<String>,
    pub artist: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpotifyError {
    /// Spotify has no media session (closed, or nothing played yet):
    /// nothing was sent.
    NotRunning,
    /// Anything else: Windows refused, timed out, no audio session in the
    /// mixer… Detail for the log.
    NotResponding(String),
}

impl SpotifyError {
    /// The text for the OSD, in the app's language.
    pub fn user_message(&self) -> &'static str {
        match self {
            Self::NotRunning => Text::SpotifyNotRunning.get(),
            Self::NotResponding(_) => Text::SpotifyNotResponding.get(),
        }
    }

    fn windows(what: &str, error: &windows::core::Error) -> Self {
        Self::NotResponding(format!("{what}: {error}"))
    }
}

/// The detail, for the log.
impl fmt::Display for SpotifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => f.write_str("Spotify has no media session (not running), nothing sent"),
            Self::NotResponding(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for SpotifyError {}

/// Position and current track, without the player state and the volume.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub position: Option<Duration>,
    pub title: Option<String>,
    pub artist: Option<String>,
}

/// Whether the Spotify app is open (a `Spotify.exe` process), even without
/// a media session yet: what Settings show. Sends nothing, from any thread.
pub fn app_open() -> bool {
    mixer::process_running()
}

/// Whether Spotify has a media session. Sends nothing.
pub fn is_running() -> bool {
    serialized(|| smtc::session().map(|session| session.is_some()).unwrap_or(false))
}

/// Player state, volume, position and current track.
pub fn state() -> Result<PlayerState, SpotifyError> {
    let start = Instant::now();
    let result = serialized(|| {
        let session = smtc::require_session()?;
        let playback = smtc::playback(&session)?;
        let now = smtc::now_playing(&session, playback)?;
        let volume = mixer::volume()?;
        Ok(PlayerState {
            playback,
            volume,
            volume_settling: false,
            position: now.position,
            title: now.title,
            artist: now.artist,
        })
    });
    match &result {
        Ok(state) => debug!(
            "spotify app: state {:?}, volume {} in {} ms",
            state.playback,
            state.volume,
            start.elapsed().as_millis()
        ),
        Err(e) => log_failure("state", e, start),
    }
    result
}

/// The player state alone: enough to choose the target of a command
/// (SPEC §1) or to know what play/pause will do.
pub fn playback() -> Result<Playback, SpotifyError> {
    let start = Instant::now();
    let result = serialized(|| smtc::playback(&smtc::require_session()?));
    match &result {
        Ok(playback) => debug!("spotify app: player state {playback:?} in {} ms", start.elapsed().as_millis()),
        Err(e) => log_failure("player state", e, start),
    }
    result
}

/// Position and current track: read around Next and Previous, to show the
/// new title once it changes.
pub fn now_playing() -> Result<NowPlaying, SpotifyError> {
    let start = Instant::now();
    let result = serialized(|| {
        let session = smtc::require_session()?;
        let playback = smtc::playback(&session)?;
        smtc::now_playing(&session, playback)
    });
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

/// The media controls give no Spotify URI: the « same track » test of
/// SPEC §1 (rule 5) falls back to the title and the artist.
pub fn track_id() -> Result<Option<String>, SpotifyError> {
    serialized(|| smtc::require_session().map(|_| None))
}

/// Spotify's volume in the mixer, 0–100.
pub fn volume() -> Result<u8, SpotifyError> {
    let start = Instant::now();
    let result = serialized(|| {
        smtc::require_session()?;
        mixer::volume()
    });
    match &result {
        Ok(volume) => debug!("spotify app: volume {volume} in {} ms", start.elapsed().as_millis()),
        Err(e) => log_failure("volume", e, start),
    }
    result
}

/// Sets Spotify's volume in the mixer to `target` (capped at 100).
pub fn set_volume(target: u8) -> Result<(), SpotifyError> {
    let start = Instant::now();
    let target = target.min(100);
    let result = serialized(|| {
        smtc::require_session()?;
        mixer::set_volume(volume_to_send(target))
    });
    log_command(&format!("set volume {target}"), &result, start);
    result
}

/// Shuffle or repeat, Spotify's two switches (SPEC §4 *Couper le son,
/// lecture aléatoire et répétition*), through its media session.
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

    fn name(self) -> &'static str {
        match self {
            Setting::Shuffling => "shuffling",
            Setting::Repeating => "repeating",
        }
    }
}

/// Whether Tinydial can read and change `setting`. Spotify's media session
/// says it offers shuffle, yet always reads it off and ignores a change
/// (PC, 12/12/2026): repeat only. The Spotify API can shuffle (SPEC §4).
pub fn can_change(setting: Setting) -> bool {
    setting == Setting::Repeating
}

/// After writing repeat, the value written stands for this long: the
/// session reads the old one for 100 to 300 ms (PC, 12/12/2026), as
/// AppleScript does on macOS.
pub const SETTING_AUTHORITY: Duration = Duration::from_secs(2);

/// The last value written to each [`Setting`], and when.
static LAST_SETTING_WRITE: Mutex<[Option<(bool, Instant)>; 2]> = Mutex::new([None, None]);

/// Whether Spotify shuffles, or repeats. Right after a write, the value
/// written ([`SETTING_AUTHORITY`]).
pub fn setting(setting: Setting) -> Result<bool, SpotifyError> {
    let start = Instant::now();
    let written = LAST_SETTING_WRITE.lock().unwrap_or_else(PoisonError::into_inner)[setting.index()];
    if let Some((value, at)) = written.filter(|(_, at)| start.saturating_duration_since(*at) < SETTING_AUTHORITY) {
        if is_running() {
            let ago = start.saturating_duration_since(at).as_millis();
            debug!("spotify app: {} {value} (written {ago} ms ago, not read)", setting.name());
            return Ok(value);
        }
    }
    let result = serialized(|| smtc::switch(&smtc::require_session()?, setting == Setting::Shuffling));
    match &result {
        Ok(on) => debug!("spotify app: {} {on} in {} ms", setting.name(), start.elapsed().as_millis()),
        Err(e) => log_failure(setting.name(), e, start),
    }
    result
}

/// Turns shuffle or repeat on or off.
pub fn set_setting(setting: Setting, on: bool) -> Result<(), SpotifyError> {
    let start = Instant::now();
    let result = serialized(|| smtc::set_switch(&smtc::require_session()?, setting == Setting::Shuffling, on));
    LAST_SETTING_WRITE.lock().unwrap_or_else(PoisonError::into_inner)[setting.index()] =
        result.is_ok().then(|| (on, Instant::now()));
    log_command(&format!("set {} {on}", setting.name()), &result, start);
    result
}

/// Toggles play/pause.
pub fn play_pause() -> Result<(), SpotifyError> {
    command("play/pause", smtc::Command::PlayPause)
}

/// Next track.
pub fn next() -> Result<(), SpotifyError> {
    command("next", smtc::Command::Next)
}

/// Previous track. Whether Spotify goes back to the start of the track
/// after a few seconds, as its own button does, is to check on a PC.
pub fn previous() -> Result<(), SpotifyError> {
    command("previous", smtc::Command::Previous)
}

fn command(action: &str, command: smtc::Command) -> Result<(), SpotifyError> {
    let start = Instant::now();
    let result = serialized(|| smtc::send(&smtc::require_session()?, command));
    log_command(action, &result, start);
    result
}

/// The volume to write so that the mixer reads back `target`: the same
/// (Spotify's N − 1 defect is in its AppleScript, not in the mixer; to
/// check on a PC).
pub fn volume_to_send(target: u8) -> u8 {
    target.min(100)
}

/// Serializes the calls, like the Apple Events on macOS.
static CALLS: Mutex<()> = Mutex::new(());

fn serialized<T>(f: impl FnOnce() -> T) -> T {
    let _guard = CALLS.lock().unwrap_or_else(PoisonError::into_inner);
    smtc::ensure_com();
    f()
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
        SpotifyError::NotResponding(_) => warn!("spotify app: {action} failed in {ms} ms: {error}"),
    }
}

/// A volume between 0 and 1 as a percentage.
fn percent(level: f32) -> u8 {
    if level.is_finite() {
        (level * 100.0).round().clamp(0.0, 100.0) as u8
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_levels_as_percentages() {
        assert_eq!(percent(0.0), 0);
        assert_eq!(percent(0.455), 46);
        assert_eq!(percent(1.0), 100);
        assert_eq!(percent(1.2), 100);
        assert_eq!(percent(f32::NAN), 0);
    }

    #[test]
    fn errors_for_the_osd_and_the_log() {
        assert_eq!(SpotifyError::NotRunning.user_message(), "Spotify n'est pas lancé");
        let other = SpotifyError::NotResponding("next: timeout".into());
        assert_eq!(other.user_message(), "Spotify ne répond pas");
        assert_eq!(other.to_string(), "next: timeout");
    }

    #[test]
    fn volume_is_written_as_is() {
        assert_eq!(volume_to_send(45), 45);
        assert_eq!(volume_to_send(130), 100);
    }
}
