//! Spotify's volume in Windows' volume mixer: the audio sessions of the
//! `Spotify.exe` processes, on every active output device (Spotify may play
//! on another device than the default one).

use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Foundation::{CloseHandle, MAX_PATH};
use windows::Win32::Media::Audio::{
    eRender, AudioSessionStateActive, IAudioSessionControl, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::{percent, SpotifyError};

const SPOTIFY_EXE: &str = "spotify.exe";

/// One of Spotify's audio sessions.
struct SpotifySession {
    volume: ISimpleAudioVolume,
    /// Sound is going through it now.
    active: bool,
}

/// Spotify's volume: the session playing sound now, else the first one.
pub fn volume() -> Result<u8, SpotifyError> {
    let sessions = spotify_sessions()?;
    let session = sessions
        .iter()
        .find(|session| session.active)
        .or_else(|| sessions.first())
        .ok_or_else(no_session)?;
    let level = unsafe { session.volume.GetMasterVolume() }.map_err(|e| SpotifyError::windows("mixer volume", &e))?;
    Ok(percent(level))
}

/// Sets every Spotify session to `volume` %, so that they stay together.
pub fn set_volume(volume: u8) -> Result<(), SpotifyError> {
    let sessions = spotify_sessions()?;
    if sessions.is_empty() {
        return Err(no_session());
    }
    let level = f32::from(volume.min(100)) / 100.0;
    for session in &sessions {
        unsafe { session.volume.SetMasterVolume(level, &GUID::zeroed()) }
            .map_err(|e| SpotifyError::windows("set mixer volume", &e))?;
    }
    Ok(())
}

fn no_session() -> SpotifyError {
    SpotifyError::NotResponding("no audio session of Spotify in the volume mixer (nothing played on this PC yet?)".into())
}

fn spotify_sessions() -> Result<Vec<SpotifySession>, SpotifyError> {
    let fail = |what: &'static str| move |e: windows::core::Error| SpotifyError::windows(what, &e);
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(fail("audio devices"))?;
    let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.map_err(fail("audio devices"))?;
    let mut found = Vec::new();
    for index in 0..unsafe { devices.GetCount() }.map_err(fail("audio devices"))? {
        let Ok(device) = (unsafe { devices.Item(index) }) else { continue };
        let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else { continue };
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else { continue };
        for session in 0..unsafe { sessions.GetCount() }.unwrap_or(0) {
            let Ok(control) = (unsafe { sessions.GetSession(session) }) else { continue };
            if let Some(spotify) = spotify_session(&control) {
                found.push(spotify);
            }
        }
    }
    Ok(found)
}

fn spotify_session(control: &IAudioSessionControl) -> Option<SpotifySession> {
    let control2: IAudioSessionControl2 = control.cast().ok()?;
    let pid = unsafe { control2.GetProcessId() }.ok()?;
    if pid == 0 || !is_spotify_process(pid) {
        return None;
    }
    let active = unsafe { control.GetState() }.is_ok_and(|state| state == AudioSessionStateActive);
    let volume = control.cast::<ISimpleAudioVolume>().ok()?;
    Some(SpotifySession { volume, active })
}

/// Whether process `pid` runs `Spotify.exe`.
fn is_spotify_process(pid: u32) -> bool {
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return false };
    let mut buffer = [0u16; MAX_PATH as usize];
    let mut size = buffer.len() as u32;
    let named = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut size) };
    let _ = unsafe { CloseHandle(process) };
    named.is_ok() && is_spotify_path(&String::from_utf16_lossy(&buffer[..size as usize]))
}

/// Whether a `Spotify.exe` process runs (the app is open, with or without a
/// media session). No COM: from any thread.
pub fn process_running() -> bool {
    // SAFETY: a snapshot of the process list, walked then closed; `entry`
    // carries its size, as the API wants.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut next = Process32FirstW(snapshot, &mut entry);
        while next.is_ok() {
            let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            if is_spotify_path(&String::from_utf16_lossy(&entry.szExeFile[..length])) {
                found = true;
                break;
            }
            next = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

fn is_spotify_path(path: &str) -> bool {
    path.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case(SPOTIFY_EXE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_executable() {
        assert!(is_spotify_path("C:\\Users\\a\\AppData\\Roaming\\Spotify\\Spotify.exe"));
        assert!(is_spotify_path("C:\\Program Files\\WindowsApps\\SpotifyAB.SpotifyMusic_1.2_x64__zpdnekdrzrea0\\Spotify.exe"));
        assert!(!is_spotify_path("C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"));
        assert!(!is_spotify_path("C:\\Tools\\NotSpotify.exe"));
    }
}
