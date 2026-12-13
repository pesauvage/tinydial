//! System events on Windows, the same as on macOS: a hidden top-level window
//! receives `WM_POWERBROADCAST` (sleep, wake) and, once registered with
//! `WTSRegisterSessionNotification`, `WM_WTSSESSION_CHANGE` (lock, unlock,
//! user switch); `NotifyUnicastIpAddressChange` reports the IPv4 addresses
//! that come and go (another Wi-Fi, a cable, Wi-Fi off), from a thread of
//! the system, posted to that window. Spotify's media session appearing or
//! going away (`SessionsChanged`, `spotify_win`) is posted there too: Spotify
//! started or quit (C8).

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};

use tracing::{debug, warn};
use windows::core::w;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{NotifyUnicastIpAddressChange, MIB_NOTIFICATION_TYPE, MIB_UNICASTIPADDRESS_ROW};
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, PostMessageW, RegisterClassExW, WM_APP, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::windows_messages::Decoder;
use super::SystemEvent;

/// Posted by the network callback.
const WM_NETWORK_CHANGED: u32 = WM_APP + 1;
/// Posted when Spotify's media session appears (`wparam` 1), goes away (0),
/// or starts or stops playing (2).
const WM_SPOTIFY_CHANGED: u32 = WM_APP + 2;

thread_local! {
    /// The handler and the decoder, on the main thread.
    static WATCH: RefCell<Option<(Box<dyn Fn(SystemEvent)>, Decoder)>> = const { RefCell::new(None) };
}

/// The hidden window, for the network callback's thread.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

pub fn watch(on_event: Box<dyn Fn(SystemEvent)>) {
    WATCH.with(|watch| *watch.borrow_mut() = Some((on_event, Decoder::default())));
    let hwnd = match create_window() {
        Ok(hwnd) => hwnd,
        Err(e) => {
            warn!("cannot watch sleep, session lock and network changes: {e}");
            return;
        }
    };
    WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
    if let Err(e) = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } {
        warn!("cannot watch the session lock: {e}");
    }
    // The notification lives as long as the app.
    let mut handle = HANDLE::default();
    let registered = unsafe { NotifyUnicastIpAddressChange(AF_INET, Some(address_changed), None, false, &mut handle) };
    if registered.is_err() {
        warn!("cannot watch the network: NotifyUnicastIpAddressChange failed ({registered:?})");
    }
    crate::spotify_win::watch_sessions(|event| {
        use crate::spotify_win::SessionEvent;
        let code = match event {
            SessionEvent::Quit => 0,
            SessionEvent::Started => 1,
            SessionEvent::PlaybackChanged => 2,
        };
        post(WM_SPOTIFY_CHANGED, code);
    });
    debug!("watching sleep, wake, session lock, network changes and Spotify");
}

fn create_window() -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None)? };
    let class_name = w!("TINYDIAL_SYSTEM");
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&class) };
    // A top-level window, never shown: message-only windows do not get
    // `WM_POWERBROADCAST`.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("Tinydial system"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// From a thread of the system: hands over to the main thread.
unsafe extern "system" fn address_changed(
    _context: *const core::ffi::c_void,
    _row: *const MIB_UNICASTIPADDRESS_ROW,
    _kind: MIB_NOTIFICATION_TYPE,
) {
    post(WM_NETWORK_CHANGED, 0);
}

/// Hands `message` over to the main thread, from any thread.
fn post(message: u32, wparam: usize) {
    let window = WINDOW.load(Ordering::Relaxed);
    if window != 0 {
        let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), message, WPARAM(wparam), LPARAM(0)) };
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let decode: Option<fn(&mut Decoder, usize) -> Option<SystemEvent>> = match message {
        WM_POWERBROADCAST => Some(Decoder::power),
        WM_WTSSESSION_CHANGE => Some(Decoder::session),
        WM_NETWORK_CHANGED => Some(|_, _| Some(SystemEvent::NetworkChanged)),
        WM_SPOTIFY_CHANGED => {
            Some(|_, code| {
                Some(match code {
                    0 => SystemEvent::SpotifyQuit,
                    1 => SystemEvent::SpotifyStarted,
                    _ => SystemEvent::SpotifyPlaybackChanged,
                })
            })
        }
        _ => None,
    };
    if let Some(decode) = decode {
        // `try_borrow_mut`: a handler that pumps messages must not panic here.
        WATCH.with(|watch| {
            if let Ok(mut watch) = watch.try_borrow_mut() {
                if let Some((on_event, decoder)) = watch.as_mut() {
                    if let Some(event) = decode(decoder, wparam.0) {
                        on_event(event);
                    }
                }
            }
        });
        if message == WM_POWERBROADCAST {
            // TRUE: Tinydial does not object.
            return LRESULT(1);
        }
        if message == WM_NETWORK_CHANGED || message == WM_SPOTIFY_CHANGED {
            return LRESULT(0);
        }
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
