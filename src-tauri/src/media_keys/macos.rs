//! The media keys on macOS (G2): an active event tap at the session level,
//! for `NX_SYSDEFINED` events only, on its own thread
//! (`tinydial-media-keys`), so that a key waiting for the players
//! ([`super::WAIT`]) never holds the main thread.
//!
//! It needs the Accessibility permission. Without it the tap cannot be
//! created, and nothing reaches Tinydial (G2, trial 1). The thread checks
//! the permission every second while the tap runs, and at once when macOS
//! says the list changed (distributed notification
//! `com.apple.accessibility.api`), then again [`RECHECK_AFTER`] later: the
//! notification can come before TCC has the change. An active tap left
//! running after the permission is removed can freeze the keyboard and the
//! mouse of the whole Mac (Apple forums, thread 844416), so it goes as soon
//! as the permission does. Without a tap (permission missing), every 5 s, to
//! see it granted. Each check asks TCC ([`trusted`]).
//!
//! Core Audio's process objects (macOS 14.2+, no permission) tell whether
//! Spotify, or another app, sends sound to this Mac's output ([`outputs`]).

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::ptr::{null_mut, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::NSEvent;
use objc2_core_foundation::{
    kCFRunLoopDefaultMode, CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, CFString,
};
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy,
    CGEventType, CGPreflightListenEventAccess, CGPreflightPostEventAccess,
};
use objc2_foundation::{NSDictionary, NSDistributedNotificationCenter, NSNotification, NSNumber, NSProcessInfo, NSString};
use tracing::{debug, error, info, warn};

/// `NX_SYSDEFINED`: the media keys, among other system events.
const NX_SYSDEFINED: u32 = 14;
/// `NX_SUBTYPE_AUX_CONTROL_BUTTONS`: the media keys' subtype.
const AUX_CONTROL_BUTTONS: i16 = 8;
/// While the tap runs: how often the permission is checked.
const GUARD_EVERY: f64 = 1.0;
/// Without the tap (permission missing): how often it is checked.
const WAIT_EVERY: f64 = 5.0;
/// After the list changed: when it is checked again. The notification came
/// 16 ms before TCC had the change (12/12/2026, macOS 27.2).
const RECHECK_AFTER: f64 = 0.5;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
    static kAXTrustedCheckOptionPrompt: *const c_void;
}

/// What macOS answers, three ways, about the permission. Each keeps an
/// answer of its own (12/12/2026): `AXIsProcessTrusted` asks TCC again only
/// when the list's notification comes, which can be before TCC has the
/// change (it kept "granted" after a removal); posting events kept "refused"
/// after the permission was given. Which one follows the list: being
/// measured (G2, 12/12/2026).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reads {
    ax: bool,
    post: bool,
    listen: bool,
}

impl Reads {
    fn now() -> Self {
        Self {
            // SAFETY: no arguments; asks TCC, or answers from its cache.
            ax: unsafe { AXIsProcessTrusted() != 0 },
            post: CGPreflightPostEventAccess(),
            listen: CGPreflightListenEventAccess(),
        }
    }

    /// Without a tap, any "granted" is worth a try: WindowServer checks the
    /// permission itself when the tap is created. With one, any "refused"
    /// removes it.
    fn permitted(self, tap: bool) -> bool {
        if tap {
            self.ax && self.post
        } else {
            self.ax || self.post
        }
    }
}

/// Tinydial has the Accessibility permission, as far as macOS tells.
pub fn trusted() -> bool {
    Reads::now().permitted(false)
}

/// The running macOS's major version (27 for 27.2).
pub fn major_version() -> isize {
    NSProcessInfo::processInfo().operatingSystemVersion().majorVersion
}

/// The run loop of the tap's thread. `CFRunLoopStop` and
/// `CFRunLoopWakeUp` may be called from any thread.
struct RunLoop(CFRetained<CFRunLoop>);
// SAFETY: only `stop` is used from other threads, which Core Foundation
// documents as thread-safe.
unsafe impl Send for RunLoop {}
unsafe impl Sync for RunLoop {}

struct Control {
    enabled: bool,
    /// Woken since the last check: check now.
    poked: bool,
}

struct Shared {
    on_key: Box<dyn Fn(i64, bool, Instant) -> bool + Send + Sync>,
    on_blocked: Box<dyn Fn(bool) + Send + Sync>,
    control: Mutex<Control>,
    wake: Condvar,
    run_loop: Mutex<Option<RunLoop>>,
    /// macOS's prompt was shown in this launch.
    asked: AtomicBool,
    /// The list changed: check again [`RECHECK_AFTER`] later.
    changed: AtomicBool,
}

impl Shared {
    fn control(&self) -> MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wakes the tap's thread: it checks the permission and the switch now.
    fn poke(&self) {
        self.control().poked = true;
        self.wake.notify_all();
        if let Some(run_loop) = self.run_loop.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            run_loop.0.stop();
        }
    }
}

/// The tap and its thread.
pub struct Tap {
    shared: Arc<Shared>,
}

impl Tap {
    /// Starts the thread, and the tap if `enabled` and permitted.
    /// `on_blocked(true)`: the keys are on but the permission is missing (the
    /// menu's line). Call on the main thread (the notification observer).
    pub fn start(
        on_key: impl Fn(i64, bool, Instant) -> bool + Send + Sync + 'static,
        enabled: bool,
        on_blocked: impl Fn(bool) + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            on_key: Box::new(on_key),
            on_blocked: Box::new(on_blocked),
            control: Mutex::new(Control { enabled, poked: false }),
            wake: Condvar::new(),
            run_loop: Mutex::new(None),
            asked: AtomicBool::new(false),
            changed: AtomicBool::new(false),
        });
        let thread = Arc::clone(&shared);
        if let Err(e) = std::thread::Builder::new().name("tinydial-media-keys".into()).spawn(move || run(thread)) {
            error!("cannot start the media keys' thread: {e}");
        }
        observe_permission(Arc::clone(&shared));
        Self { shared }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.shared.control().enabled = enabled;
        self.shared.poke();
    }

    /// macOS's prompt, once per launch: it adds Tinydial to the list (turned
    /// off) and offers to open System Settings.
    pub fn prompt(&self) {
        if self.shared.asked.swap(true, Ordering::SeqCst) {
            return;
        }
        autoreleasepool(|_| {
            // SAFETY: a static CFString, toll-free bridged with NSString.
            let key = unsafe { &*kAXTrustedCheckOptionPrompt.cast::<NSString>() };
            let options = NSDictionary::from_slices(&[key], &[&*NSNumber::numberWithBool(true)]);
            // SAFETY: NSDictionary is toll-free bridged with CFDictionary.
            let trusted = unsafe { AXIsProcessTrustedWithOptions(Retained::as_ptr(&options).cast()) != 0 };
            info!("Accessibility permission asked (macOS prompt), trusted: {trusted}");
        });
    }

    pub fn check(&self) {
        self.shared.poke();
    }
}

/// macOS posts `com.apple.accessibility.api` when the Accessibility list
/// changes: check at once rather than at the next second, and again soon.
fn observe_permission(shared: Arc<Shared>) {
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        debug!("Accessibility list changed");
        shared.changed.store(true, Ordering::SeqCst);
        shared.poke();
    });
    let center = NSDistributedNotificationCenter::defaultCenter();
    let name = NSString::from_str("com.apple.accessibility.api");
    // SAFETY: the block lives as long as the observer, which lives as long
    // as the app.
    let token = unsafe { center.addObserverForName_object_queue_usingBlock(Some(&name), None, None, &block) };
    std::mem::forget(token);
}

/// The tap's thread: follows the switch and the permission.
fn run(shared: Arc<Shared>) {
    let Some(run_loop) = CFRunLoop::current() else {
        error!("media keys: no run loop on the tap's thread");
        return;
    };
    *shared.run_loop.lock().unwrap_or_else(PoisonError::into_inner) = Some(RunLoop(run_loop.clone()));
    let mut tap: Option<Installed> = None;
    let mut blocked: Option<bool> = None;
    let mut last: Option<(Reads, Option<bool>)> = None;
    let report = |blocked: &mut Option<bool>, now: bool| {
        if *blocked != Some(now) {
            *blocked = Some(now);
            (shared.on_blocked)(now);
        }
    };
    loop {
        {
            let mut control = shared.control();
            while !control.enabled {
                if let Some(installed) = tap.take() {
                    installed.remove();
                    info!("media keys: tap removed (turned off)");
                }
                report(&mut blocked, false);
                control = shared.wake.wait(control).unwrap_or_else(PoisonError::into_inner);
            }
            control.poked = false;
        }
        let reads = Reads::now();
        let running = tap.as_ref().map(|installed| CGEvent::tap_is_enabled(&installed.port));
        if last != Some((reads, running)) {
            last = Some((reads, running));
            debug!(
                "media keys: AXIsProcessTrusted {}, post events {}, listen events {}, tap {running:?}",
                reads.ax, reads.post, reads.listen
            );
        }
        let permitted = reads.permitted(tap.is_some());
        let step = next_move(permitted, running);
        match step {
            Move::Install => tap = Installed::new(&shared, &run_loop),
            Move::Remove => {
                if let Some(installed) = tap.take() {
                    installed.remove();
                }
                warn!("media keys: Accessibility permission removed, tap removed");
            }
            Move::Enable => {
                if let Some(installed) = &tap {
                    CGEvent::tap_enable(&installed.port, true);
                    info!("media keys: tap enabled again");
                }
            }
            Move::Keep => {}
        }
        // Switch on, a tap runs exactly when the permission is there: a tap
        // WindowServer refused to create means it is missing.
        let granted = tap.is_some();
        if blocked != Some(!granted) {
            if granted {
                info!("media keys: Accessibility permission granted");
            } else if step != Move::Remove {
                warn!("media keys: Accessibility permission missing, the keys stay with the system");
            }
        }
        report(&mut blocked, !granted);
        let every = next_check(tap.is_some(), shared.changed.swap(false, Ordering::SeqCst));
        if tap.is_some() {
            // The tap's events come through the run loop.
            // SAFETY: a Core Foundation constant.
            let mode = unsafe { kCFRunLoopDefaultMode };
            CFRunLoop::run_in_mode(mode, every, false);
        } else {
            // A run loop without a source returns at once: the thread spun
            // at 99 % of a core while the permission was missing
            // (12/12/2026). Without a tap, it sleeps until woken.
            let control = shared.control();
            let _ = shared
                .wake
                .wait_timeout_while(control, Duration::from_secs_f64(every), |c| c.enabled && !c.poked)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// What the tap's thread does once it has checked the permission, the
/// switch being on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Install,
    /// The permission is gone: an active tap left running could freeze the
    /// keyboard and the mouse (module doc).
    Remove,
    /// The system disabled the tap (timeout, user input) and the
    /// permission is still there.
    Enable,
    Keep,
}

/// In how many seconds the thread checks the permission again, unless woken.
/// `changed`: the list's notification came since the last check.
fn next_check(tap: bool, changed: bool) -> f64 {
    match (changed, tap) {
        (true, _) => RECHECK_AFTER,
        (false, true) => GUARD_EVERY,
        (false, false) => WAIT_EVERY,
    }
}

/// `tap`: none installed, or whether the installed one is enabled.
fn next_move(permitted: bool, tap: Option<bool>) -> Move {
    match (permitted, tap) {
        (true, None) => Move::Install,
        (false, Some(_)) => Move::Remove,
        (true, Some(false)) => Move::Enable,
        (true, Some(true)) | (false, None) => Move::Keep,
    }
}

/// An installed tap.
struct Installed {
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
}

impl Installed {
    fn new(shared: &Arc<Shared>, run_loop: &CFRunLoop) -> Option<Self> {
        let mask: CGEventMask = 1 << NX_SYSDEFINED;
        // SAFETY: `info` is the `Shared`, which the thread keeps alive for
        // as long as the tap exists.
        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(on_event),
                Arc::as_ptr(shared) as *mut c_void,
            )
        };
        let Some(port) = port else {
            // Without the permission: logged by the thread when it changes.
            debug!("media keys: the tap could not be created");
            return None;
        };
        let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
            warn!("media keys: no run loop source for the tap");
            port.invalidate();
            return None;
        };
        // SAFETY: a Core Foundation constant.
        run_loop.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
        CGEvent::tap_enable(&port, true);
        info!("media keys: tap installed");
        Some(Self { port, source })
    }

    fn remove(self) {
        CGEvent::tap_enable(&self.port, false);
        self.source.invalidate();
        self.port.invalidate();
    }
}

/// The tap's callback, on the tap's thread: only `NX_SYSDEFINED` events, of
/// which only the media keys (subtype 8) are read.
unsafe extern "C-unwind" fn on_event(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    info: *mut c_void,
) -> *mut CGEvent {
    let pass = event.as_ptr();
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        warn!("media keys: the system disabled the tap ({}), enabling it again", kind.0);
        // The thread's loop checks the permission, then enables it.
        if let Some(run_loop) = CFRunLoop::current() {
            run_loop.stop();
        }
        return pass;
    }
    if kind.0 != NX_SYSDEFINED {
        return pass;
    }
    // SAFETY: `info` is the `Shared` given to `tap_create`, alive while the
    // tap exists.
    let shared = unsafe { &*(info as *const Shared) };
    // SAFETY: the system hands a valid event for the callback's duration.
    let cg = unsafe { event.as_ref() };
    // A panic must not cross into Core Graphics: the key goes to the system.
    let swallow = std::panic::catch_unwind(AssertUnwindSafe(|| {
        autoreleasepool(|_| {
            let ns = NSEvent::eventWithCGEvent(cg)?;
            if ns.subtype().0 != AUX_CONTROL_BUTTONS {
                return None;
            }
            let held = CGEventFlags::MaskShift | CGEventFlags::MaskControl | CGEventFlags::MaskAlternate | CGEventFlags::MaskCommand;
            let modified = CGEvent::flags(Some(cg)).intersects(held);
            Some((shared.on_key)(ns.data1() as i64, modified, Instant::now()))
        })
    }));
    match swallow {
        Ok(Some(true)) => null_mut(),
        Ok(_) => pass,
        Err(_) => {
            error!("media keys: the key handler panicked, the key goes to the system");
            pass
        }
    }
}

// --- Core Audio ---------------------------------------------------------------

#[repr(C)]
struct AudioObjectPropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
}

const fn four_cc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

const SYSTEM_OBJECT: u32 = 1;
const SCOPE_GLOBAL: u32 = four_cc(b"glob");
const PROCESS_OBJECT_LIST: u32 = four_cc(b"prs#");
const PROCESS_PID: u32 = four_cc(b"ppid");
const PROCESS_BUNDLE_ID: u32 = four_cc(b"pbid");
const PROCESS_IS_RUNNING_OUTPUT: u32 = four_cc(b"piro");
const SPOTIFY_BUNDLE_ID: &str = "com.spotify.client";

/// Who sends sound to this Mac's output now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outputs {
    /// The Spotify app (or one of its helpers).
    pub spotify: bool,
    /// Any other app, Tinydial aside.
    pub other: bool,
}

fn address(selector: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { selector, scope: SCOPE_GLOBAL, element: 0 }
}

/// A plain value property of an audio object.
fn property<T: Default>(object: u32, selector: u32) -> Option<T> {
    let mut value = T::default();
    let mut size = std::mem::size_of::<T>() as u32;
    // SAFETY: `value` has room for `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(object, &address(selector), 0, std::ptr::null(), &mut size, (&raw mut value).cast())
    };
    (status == 0).then_some(value)
}

fn bundle_id(object: u32) -> Option<String> {
    let mut raw: *const c_void = std::ptr::null();
    let mut size = std::mem::size_of::<*const c_void>() as u32;
    // SAFETY: the property is a CFStringRef that the caller releases.
    let status = unsafe {
        AudioObjectGetPropertyData(object, &address(PROCESS_BUNDLE_ID), 0, std::ptr::null(), &mut size, (&raw mut raw).cast())
    };
    let raw = NonNull::new(raw.cast_mut().cast::<CFString>()).filter(|_| status == 0)?;
    // SAFETY: a +1 CFString (the Copy rule of Core Audio's properties).
    let string = unsafe { CFRetained::from_raw(raw) };
    Some(string.to_string())
}

/// Reads Core Audio's process objects (a few ms; no permission).
pub fn outputs() -> Outputs {
    let started = Instant::now();
    let list = address(PROCESS_OBJECT_LIST);
    let mut size = 0u32;
    // SAFETY: a size query on the system object.
    let status = unsafe { AudioObjectGetPropertyDataSize(SYSTEM_OBJECT, &list, 0, std::ptr::null(), &mut size) };
    if status != 0 {
        debug!("audio processes: size query failed ({status})");
        return Outputs::default();
    }
    let mut ids = vec![0u32; size as usize / std::mem::size_of::<u32>()];
    // SAFETY: `ids` has room for `size` bytes.
    let status =
        unsafe { AudioObjectGetPropertyData(SYSTEM_OBJECT, &list, 0, std::ptr::null(), &mut size, ids.as_mut_ptr().cast()) };
    if status != 0 {
        debug!("audio processes: list query failed ({status})");
        return Outputs::default();
    }
    ids.truncate(size as usize / std::mem::size_of::<u32>());
    let own = std::process::id() as i32;
    let mut outputs = Outputs::default();
    for id in ids {
        if property::<u32>(id, PROCESS_IS_RUNNING_OUTPUT).unwrap_or(0) == 0 {
            continue;
        }
        if property::<i32>(id, PROCESS_PID) == Some(own) {
            continue;
        }
        match bundle_id(id) {
            Some(bundle) if bundle.starts_with(SPOTIFY_BUNDLE_ID) => outputs.spotify = true,
            _ => outputs.other = true,
        }
    }
    debug!("audio processes: {outputs:?} ({} ms)", started.elapsed().as_millis());
    outputs
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn four_char_codes_match_the_sdk() {
        assert_eq!(PROCESS_OBJECT_LIST, 0x7072_7323); // 'prs#'
        assert_eq!(SCOPE_GLOBAL, 0x676C_6F62); // 'glob'
        assert_eq!(PROCESS_IS_RUNNING_OUTPUT, 0x7069_726F); // 'piro'
    }

    #[test]
    fn reads_the_audio_processes() {
        // Whatever plays, the read works and never counts Tinydial itself.
        let _ = outputs();
    }

    #[test]
    fn the_tap_follows_the_permission() {
        assert_eq!(next_move(true, None), Move::Install);
        assert_eq!(next_move(true, Some(true)), Move::Keep);
        assert_eq!(next_move(false, None), Move::Keep);
    }

    #[test]
    fn a_removed_permission_removes_the_tap_even_disabled() {
        assert_eq!(next_move(false, Some(true)), Move::Remove);
        assert_eq!(next_move(false, Some(false)), Move::Remove);
    }

    #[test]
    fn a_tap_disabled_by_the_system_is_enabled_again_while_permitted() {
        assert_eq!(next_move(true, Some(false)), Move::Enable);
    }

    #[test]
    fn a_list_change_is_checked_again_soon() {
        // The notification can come before TCC has the change.
        assert_eq!(next_check(true, true), RECHECK_AFTER);
        assert_eq!(next_check(false, true), RECHECK_AFTER);
        assert!(RECHECK_AFTER < GUARD_EVERY);
        assert_eq!(next_check(true, false), GUARD_EVERY);
        assert_eq!(next_check(false, false), WAIT_EVERY);
    }

    #[test]
    fn any_refusal_removes_the_tap_and_any_grant_tries_one() {
        let reads = |ax, post| Reads { ax, post, listen: false };
        // With a tap: both must still say granted.
        assert!(reads(true, true).permitted(true));
        assert!(!reads(true, false).permitted(true));
        assert!(!reads(false, true).permitted(true));
        // Without: one is enough to try, WindowServer decides.
        assert!(reads(true, false).permitted(false));
        assert!(reads(false, true).permitted(false));
        assert!(!reads(false, false).permitted(false));
    }

    #[test]
    fn reads_the_permission() {
        // Whatever this process may do, the read works and gives the same
        // answer twice in a row.
        assert_eq!(trusted(), trusted());
    }

    #[test]
    fn wait_is_shorter_than_a_tap_timeout() {
        // macOS disables a tap whose callback takes about a second.
        assert!(super::super::WAIT < Duration::from_millis(500));
    }
}
