//! Spotify's session in Windows' media controls (SMTC): the one that the
//! media flyout and the keyboard's media keys drive.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tracing::debug;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Foundation::TypedEventHandler;
use windows::Media::MediaPlaybackAutoRepeatMode as RepeatMode;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows_future::IAsyncOperation;

use super::{NowPlaying, Playback, SpotifyError, CALL_TIMEOUT};

/// 100 ns ticks between 1601-01-01 (Windows' `DateTime`) and 1970-01-01.
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;

thread_local! {
    /// The session manager, asked for once per thread.
    static MANAGER: RefCell<Option<Manager>> = const { RefCell::new(None) };
    static COM: RefCell<bool> = const { RefCell::new(false) };
}

/// Joins COM's multithreaded apartment, once per thread: WinRT and Core
/// Audio need it. A thread already in an apartment keeps it.
pub fn ensure_com() {
    COM.with(|done| {
        if !*done.borrow() {
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            debug!("spotify app: COM on this thread: {result:?}");
            *done.borrow_mut() = true;
        }
    });
}

/// What the media controls can send.
#[derive(Clone, Copy, Debug)]
pub enum Command {
    PlayPause,
    Next,
    Previous,
}

/// Spotify's session, if it has one. The desktop app is `Spotify.exe`; the
/// Microsoft Store one `SpotifyAB.SpotifyMusic_…!Spotify`. A browser
/// playing the web player has the browser's id, and is not taken.
pub fn session() -> Result<Option<Session>, SpotifyError> {
    let sessions = match manager()?.GetSessions() {
        Ok(sessions) => sessions,
        Err(e) => {
            // The manager may have gone stale (Explorer restarted): ask again once.
            debug!("spotify app: media sessions failed ({e}), asking for a new manager");
            MANAGER.with(|cell| cell.borrow_mut().take());
            manager()?.GetSessions().map_err(|e| SpotifyError::windows("media sessions", &e))?
        }
    };
    let size = sessions.Size().map_err(|e| SpotifyError::windows("media sessions", &e))?;
    for index in 0..size {
        let Ok(session) = sessions.GetAt(index) else { continue };
        let Ok(id) = session.SourceAppUserModelId() else { continue };
        let id = id.to_string_lossy();
        if is_spotify(&id) {
            debug!("spotify app: media session {id:?}");
            return Ok(Some(session));
        }
    }
    debug!("spotify app: no Spotify media session among {size}");
    Ok(None)
}

/// Spotify's session among the manager's, if any.
fn spotify_session(manager: &Manager) -> windows::core::Result<Option<Session>> {
    let sessions = manager.GetSessions()?;
    for index in 0..sessions.Size()? {
        let Ok(session) = sessions.GetAt(index) else { continue };
        if let Ok(id) = session.SourceAppUserModelId() {
            if is_spotify(&id.to_string_lossy()) {
                return Ok(Some(session));
            }
        }
    }
    Ok(None)
}

/// What [`watch_sessions`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    /// Spotify's media session appeared: Spotify started (C8).
    Started,
    /// It went away: Spotify quit (C8).
    Quit,
    /// Spotify started or stopped playing (C9): not each new track.
    PlaybackChanged,
}

/// Whether `session` says it plays.
fn is_playing(session: &Session) -> bool {
    session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .is_ok_and(|status| playback_from(status) == Playback::Playing)
}

/// What the watch keeps: Spotify's session while it is there, and its
/// last playback state.
struct Watched {
    on_event: Box<dyn Fn(SessionEvent) + Send + Sync>,
    session: Mutex<Option<Session>>,
    playing: AtomicBool,
}

impl Watched {
    /// The manager's sessions changed: Spotify's appeared or went away.
    fn sessions_changed(self: &Arc<Self>, manager: &Manager) -> windows::core::Result<()> {
        let found = spotify_session(manager)?;
        let mut current = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        match (current.is_some(), found) {
            (false, Some(session)) => {
                self.follow(&session);
                *current = Some(session);
                drop(current);
                (self.on_event)(SessionEvent::Started);
            }
            (true, None) => {
                *current = None;
                drop(current);
                (self.on_event)(SessionEvent::Quit);
            }
            _ => {}
        }
        Ok(())
    }

    /// Follows the playback state of Spotify's `session`.
    fn follow(self: &Arc<Self>, session: &Session) {
        self.playing.store(is_playing(session), Ordering::Relaxed);
        let watched = Arc::downgrade(self);
        let handler = TypedEventHandler::new(move |sender: windows::core::Ref<Session>, _| {
            if let (Some(watched), Some(session)) = (watched.upgrade(), sender.as_ref()) {
                let playing = is_playing(session);
                if watched.playing.swap(playing, Ordering::Relaxed) != playing {
                    (watched.on_event)(SessionEvent::PlaybackChanged);
                }
            }
            Ok(())
        });
        if let Err(e) = session.PlaybackInfoChanged(&handler) {
            tracing::warn!("cannot follow Spotify's playback: {e}");
        }
    }
}

/// Calls `on_event` when Spotify's media session appears or goes away
/// (Spotify started or quit, C8), and when Spotify starts or stops playing
/// (C9): Windows' `SessionsChanged` and `PlaybackInfoChanged` events, no
/// polling, from a thread of its own that keeps the manager.
pub fn watch_sessions(on_event: impl Fn(SessionEvent) + Send + Sync + 'static) {
    let spawned = std::thread::Builder::new().name("spotify-sessions".into()).spawn(move || {
        ensure_com();
        let manager = match manager() {
            Ok(manager) => manager,
            Err(e) => {
                tracing::warn!("cannot watch Spotify's media session: {e}");
                return;
            }
        };
        let watched = Arc::new(Watched {
            on_event: Box::new(on_event),
            session: Mutex::new(None),
            playing: AtomicBool::new(false),
        });
        if let Ok(Some(session)) = spotify_session(&manager) {
            watched.follow(&session);
            *watched.session.lock().unwrap_or_else(PoisonError::into_inner) = Some(session);
        }
        let on_sessions = watched.clone();
        let handler = TypedEventHandler::new(move |sender: windows::core::Ref<Manager>, _| {
            match sender.as_ref() {
                Some(manager) => on_sessions.sessions_changed(manager),
                None => Ok(()),
            }
        });
        if let Err(e) = manager.SessionsChanged(&handler) {
            tracing::warn!("cannot watch Spotify's media session: {e}");
            return;
        }
        debug!("spotify app: watching the media sessions");
        // The manager, the session and their handlers live as long as the app.
        loop {
            std::thread::park();
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("cannot watch Spotify's media session: {e}");
    }
}

/// Spotify's session, or [`SpotifyError::NotRunning`].
pub fn require_session() -> Result<Session, SpotifyError> {
    session()?.ok_or(SpotifyError::NotRunning)
}

fn is_spotify(app_id: &str) -> bool {
    app_id.to_ascii_lowercase().contains("spotify")
}

fn manager() -> Result<Manager, SpotifyError> {
    MANAGER.with(|cell| {
        if let Some(manager) = cell.borrow().as_ref() {
            return Ok(manager.clone());
        }
        let request = Manager::RequestAsync().map_err(|e| SpotifyError::windows("media session manager", &e))?;
        let manager = wait(request, "media session manager")?;
        *cell.borrow_mut() = Some(manager.clone());
        Ok(manager)
    })
}

pub fn playback(session: &Session) -> Result<Playback, SpotifyError> {
    let status = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map_err(|e| SpotifyError::windows("playback info", &e))?;
    Ok(playback_from(status))
}

/// Whether Spotify shuffles (`shuffle`) or repeats, as its session tells.
/// Repeat is on for the playlist and for one track alike.
pub fn switch(session: &Session, shuffle: bool) -> Result<bool, SpotifyError> {
    let what = if shuffle { "shuffle" } else { "repeat" };
    let info = session.GetPlaybackInfo().map_err(|e| SpotifyError::windows("playback info", &e))?;
    if let Ok(controls) = info.Controls() {
        debug!(
            "spotify app: media session offers shuffle {:?}, repeat {:?}",
            controls.IsShuffleEnabled().ok(),
            controls.IsRepeatEnabled().ok()
        );
    }
    let value = if shuffle {
        info.IsShuffleActive().and_then(|value| value.Value())
    } else {
        info.AutoRepeatMode().and_then(|value| value.Value()).map(|mode| mode != RepeatMode::None)
    };
    // Null when the session does not report it.
    value.map_err(|e| SpotifyError::windows(&format!("{what} (not reported by Spotify's media session?)"), &e))
}

/// Turns shuffle (`shuffle`) or repeat (the playlist) on or off.
pub fn set_switch(session: &Session, shuffle: bool, on: bool) -> Result<(), SpotifyError> {
    let what = if shuffle { "change shuffle" } else { "change repeat" };
    let request = if shuffle {
        session.TryChangeShuffleActiveAsync(on)
    } else {
        session.TryChangeAutoRepeatModeAsync(if on { RepeatMode::List } else { RepeatMode::None })
    }
    .map_err(|e| SpotifyError::windows(what, &e))?;
    if wait(request, what)? {
        Ok(())
    } else {
        Err(SpotifyError::NotResponding(format!("{what}: refused by Spotify's media session")))
    }
}

/// `Changing` is a track change, usually while playing; `Opened`, a track
/// loaded but not started.
fn playback_from(status: Status) -> Playback {
    match status {
        Status::Playing | Status::Changing => Playback::Playing,
        Status::Paused | Status::Opened => Playback::Paused,
        _ => Playback::Stopped,
    }
}

pub fn now_playing(session: &Session, playback: Playback) -> Result<NowPlaying, SpotifyError> {
    let request = session
        .TryGetMediaPropertiesAsync()
        .map_err(|e| SpotifyError::windows("media properties", &e))?;
    let properties = wait(request, "media properties")?;
    let text = |value: windows::core::Result<windows::core::HSTRING>| {
        value.ok().map(|text| text.to_string_lossy()).filter(|text| !text.is_empty())
    };
    let title = text(properties.Title());
    let artist = text(properties.Artist());
    Ok(NowPlaying { position: position(session, playback), title, artist })
}

/// The position in the track, moved on by the time since Spotify last told
/// it while playing; `None` if Spotify gives no timeline.
fn position(session: &Session, playback: Playback) -> Option<Duration> {
    let timeline = session.GetTimelineProperties().ok()?;
    let position = timeline.Position().ok()?.Duration;
    let end = timeline.EndTime().ok()?.Duration;
    let updated = timeline.LastUpdatedTime().ok()?.UniversalTime;
    let now = now_ticks();
    current_position(position, end, updated, now, playback == Playback::Playing)
}

/// See [`position`]; all in 100 ns ticks.
fn current_position(position: i64, end: i64, updated: i64, now: i64, playing: bool) -> Option<Duration> {
    if position <= 0 && end <= 0 {
        return None;
    }
    let since = if playing && updated > 0 { (now - updated).max(0) } else { 0 };
    let mut ticks = position.max(0) + since;
    if end > 0 {
        ticks = ticks.min(end);
    }
    Some(Duration::from_nanos(ticks as u64 * 100))
}

fn now_ticks() -> i64 {
    let since_unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    UNIX_EPOCH_TICKS + (since_unix.as_nanos() / 100) as i64
}

pub fn send(session: &Session, command: Command) -> Result<(), SpotifyError> {
    let what = match command {
        Command::PlayPause => "toggle play/pause",
        Command::Next => "skip next",
        Command::Previous => "skip previous",
    };
    let request = match command {
        Command::PlayPause => session.TryTogglePlayPauseAsync(),
        Command::Next => session.TrySkipNextAsync(),
        Command::Previous => session.TrySkipPreviousAsync(),
    }
    .map_err(|e| SpotifyError::windows(what, &e))?;
    if wait(request, what)? {
        Ok(())
    } else {
        Err(SpotifyError::NotResponding(format!("{what}: refused by Spotify's media session")))
    }
}

/// The result of `operation`, or an error after [`CALL_TIMEOUT`].
fn wait<T>(operation: IAsyncOperation<T>, what: &str) -> Result<T, SpotifyError>
where
    T: windows::core::RuntimeType + Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    operation
        .when(move |result| {
            let _ = sender.send(result);
        })
        .map_err(|e| SpotifyError::windows(what, &e))?;
    match receiver.recv_timeout(CALL_TIMEOUT) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(SpotifyError::windows(what, &e)),
        Err(_) => {
            let _ = operation.Cancel();
            Err(SpotifyError::NotResponding(format!("{what}: no answer within {CALL_TIMEOUT:?}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 10_000_000;

    #[test]
    fn spotify_sessions_only() {
        assert!(is_spotify("Spotify.exe"));
        assert!(is_spotify("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"));
        assert!(!is_spotify("Chrome"));
        assert!(!is_spotify("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"));
    }

    #[test]
    fn playback_states() {
        assert_eq!(playback_from(Status::Playing), Playback::Playing);
        assert_eq!(playback_from(Status::Changing), Playback::Playing);
        assert_eq!(playback_from(Status::Paused), Playback::Paused);
        assert_eq!(playback_from(Status::Stopped), Playback::Stopped);
        assert_eq!(playback_from(Status::Closed), Playback::Stopped);
    }

    #[test]
    fn position_moves_on_while_playing() {
        let updated = 1_000 * SECOND;
        let at = |now, playing| current_position(10 * SECOND, 200 * SECOND, updated, now, playing);
        assert_eq!(at(updated + 5 * SECOND, true), Some(Duration::from_secs(15)));
        assert_eq!(at(updated + 5 * SECOND, false), Some(Duration::from_secs(10)), "paused: as told");
        assert_eq!(at(updated + 500 * SECOND, true), Some(Duration::from_secs(200)), "never past the end");
        assert_eq!(current_position(0, 0, updated, updated, true), None, "no timeline");
    }
}
