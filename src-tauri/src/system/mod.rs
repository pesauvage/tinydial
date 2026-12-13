//! System events the player reacts to: sleep and wake, session lock, network
//! changes (SPEC §4 *Sonos*: the discovery runs again on wake and after a
//! network change; SPEC §6: no polling while asleep or locked), and the
//! Spotify app starting or quitting (C8) and its playback starting or
//! stopping (C9): the tray at once, not at the next poll.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_messages;

/// A change of the system's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
pub enum SystemEvent {
    /// The computer is going to sleep.
    Sleep,
    /// It woke up.
    Wake,
    /// The screen is locked, or another user took the session.
    Lock,
    Unlock,
    /// The network changed (another Wi-Fi, a cable, an address): comes in
    /// bursts.
    NetworkChanged,
    /// The Spotify app started (macOS: launched; Windows: its media
    /// session appeared).
    SpotifyStarted,
    /// The Spotify app quit.
    SpotifyQuit,
    /// The Spotify app started or stopped playing (C9), whoever asked: the
    /// target may change (SPEC §1, rule of the player playing).
    SpotifyPlaybackChanged,
}

/// Calls `on_event` for each system event, on the main thread, for the
/// app's lifetime. Call once, on the main thread.
pub fn watch(on_event: impl Fn(SystemEvent) + 'static) {
    #[cfg(target_os = "macos")]
    macos::watch(Box::new(on_event));
    #[cfg(windows)]
    windows::watch(Box::new(on_event));
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = on_event;
}
