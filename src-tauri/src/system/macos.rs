//! System events on macOS: `NSWorkspace` for sleep, wake and session
//! switches, the distributed `com.apple.screenIsLocked` notifications for the
//! lock screen, and the System Configuration dynamic store for network
//! changes (the primary IPv4 service and the interfaces' addresses).
//! `NSWorkspace` also tells when an app launches or terminates: Spotify's
//! (`com.spotify.client`) become [`SystemEvent::SpotifyStarted`] and
//! [`SystemEvent::SpotifyQuit`] (C8). Nothing is launched. Spotify posts the
//! distributed `com.spotify.client.PlaybackStateChanged` notification, with
//! its « Player State » (Playing, Paused, Stopped): a change of that state is
//! [`SystemEvent::SpotifyPlaybackChanged`] (C9), not each new track.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey, NSWorkspaceDidLaunchApplicationNotification,
    NSWorkspaceDidTerminateApplicationNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{NSArray, NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSString};
use tracing::{debug, warn};

use super::SystemEvent;

#[repr(C)]
struct SCDynamicStoreContext {
    version: isize,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
}

type SCDynamicStoreCallBack = extern "C" fn(store: *const c_void, changed_keys: *const c_void, info: *mut c_void);

#[link(name = "SystemConfiguration", kind = "framework")]
extern "C" {
    fn SCDynamicStoreCreate(
        allocator: *const c_void,
        name: *const c_void,
        callout: SCDynamicStoreCallBack,
        context: *mut SCDynamicStoreContext,
    ) -> *mut c_void;
    fn SCDynamicStoreSetNotificationKeys(store: *mut c_void, keys: *const c_void, patterns: *const c_void) -> u8;
    fn SCDynamicStoreCreateRunLoopSource(allocator: *const c_void, store: *mut c_void, order: isize) -> *mut c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    static kCFRunLoopCommonModes: *const c_void;
}

type Handler = Rc<dyn Fn(SystemEvent)>;

pub fn watch(on_event: Box<dyn Fn(SystemEvent)>) {
    let handler: Handler = Rc::from(on_event);
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    let observe = |center: &NSNotificationCenter, name: &NSString, event: SystemEvent| {
        let handler = Rc::clone(&handler);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| handler(event));
        let token = unsafe { center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) };
        // Observers live as long as the app.
        std::mem::forget(token);
    };
    unsafe {
        observe(&workspace, NSWorkspaceWillSleepNotification, SystemEvent::Sleep);
        observe(&workspace, NSWorkspaceDidWakeNotification, SystemEvent::Wake);
        observe(&workspace, NSWorkspaceSessionDidResignActiveNotification, SystemEvent::Lock);
        observe(&workspace, NSWorkspaceSessionDidBecomeActiveNotification, SystemEvent::Unlock);
    }
    // Spotify's last « Player State » (below): forgotten when it quits, so
    // that playing again after a relaunch counts as a change.
    let last_state = Rc::new(std::cell::RefCell::new(None::<String>));
    // Spotify launched or quit: only its notifications count.
    let observe_spotify = |name: &NSString, event: SystemEvent| {
        let handler = Rc::clone(&handler);
        let last_state = Rc::clone(&last_state);
        let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
            if is_spotify(unsafe { notification.as_ref() }) {
                if event == SystemEvent::SpotifyQuit {
                    last_state.borrow_mut().take();
                }
                handler(event);
            }
        });
        let token = unsafe { workspace.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) };
        std::mem::forget(token);
    };
    unsafe {
        observe_spotify(NSWorkspaceDidLaunchApplicationNotification, SystemEvent::SpotifyStarted);
        observe_spotify(NSWorkspaceDidTerminateApplicationNotification, SystemEvent::SpotifyQuit);
    }
    let distributed: Retained<NSDistributedNotificationCenter> = NSDistributedNotificationCenter::defaultCenter();
    observe(&distributed, &NSString::from_str("com.apple.screenIsLocked"), SystemEvent::Lock);
    observe(&distributed, &NSString::from_str("com.apple.screenIsUnlocked"), SystemEvent::Unlock);
    let playback_handler = Rc::clone(&handler);
    let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
        let state = player_state(unsafe { notification.as_ref() });
        let changed = last_state.borrow().as_deref() != Some(state.as_str());
        if changed {
            debug!("spotify app: player state {state}");
            *last_state.borrow_mut() = Some(state);
            playback_handler(SystemEvent::SpotifyPlaybackChanged);
        }
    });
    let name = NSString::from_str("com.spotify.client.PlaybackStateChanged");
    let token = unsafe { distributed.addObserverForName_object_queue_usingBlock(Some(&name), None, None, &block) };
    std::mem::forget(token);
    watch_network(handler);
}

/// Whether an `NSWorkspace` launch or termination notification is
/// Spotify's.
fn is_spotify(notification: &NSNotification) -> bool {
    let Some(info) = notification.userInfo() else { return false };
    let Some(app) = info.objectForKey(unsafe { NSWorkspaceApplicationKey }) else { return false };
    let Ok(app) = app.downcast::<NSRunningApplication>() else { return false };
    app.bundleIdentifier().is_some_and(|id| id.to_string() == crate::spotify_mac::SPOTIFY_BUNDLE_ID)
}

/// The « Player State » of Spotify's `PlaybackStateChanged` notification.
fn player_state(notification: &NSNotification) -> String {
    notification
        .userInfo()
        .and_then(|info| info.objectForKey(&NSString::from_str("Player State")))
        .and_then(|state| state.downcast::<NSString>().ok())
        .map_or_else(|| "unknown".to_owned(), |state| state.to_string())
}

extern "C" fn network_changed(_store: *const c_void, _keys: *const c_void, info: *mut c_void) {
    // SAFETY: `info` is the leaked `Handler` of `watch_network`, used on the
    // main run loop only.
    let handler = unsafe { &*(info as *const Handler) };
    handler(SystemEvent::NetworkChanged);
}

fn watch_network(handler: Handler) {
    let info = Box::into_raw(Box::new(handler)).cast::<c_void>();
    let mut context = SCDynamicStoreContext { version: 0, info, retain: None, release: None, copy_description: None };
    let name = NSString::from_str("Tinydial");
    // NSString and NSArray are toll-free bridged with CFString and CFArray.
    let keys = NSArray::from_retained_slice(&[NSString::from_str("State:/Network/Global/IPv4")]);
    let patterns = NSArray::from_retained_slice(&[NSString::from_str("State:/Network/Interface/[^/]+/IPv4")]);
    unsafe {
        let store = SCDynamicStoreCreate(
            std::ptr::null(),
            Retained::as_ptr(&name).cast(),
            network_changed,
            &mut context,
        );
        if store.is_null() {
            warn!("cannot watch the network: SCDynamicStoreCreate failed");
            drop(Box::from_raw(info.cast::<Handler>()));
            return;
        }
        if SCDynamicStoreSetNotificationKeys(store, Retained::as_ptr(&keys).cast(), Retained::as_ptr(&patterns).cast()) == 0 {
            warn!("cannot watch the network: SCDynamicStoreSetNotificationKeys failed");
            return;
        }
        let source = SCDynamicStoreCreateRunLoopSource(std::ptr::null(), store, 0);
        if source.is_null() {
            warn!("cannot watch the network: no run loop source");
            return;
        }
        CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
        // The store, its source and the handler live as long as the app.
    }
    debug!("watching sleep, wake, session lock, network changes and Spotify");
}
