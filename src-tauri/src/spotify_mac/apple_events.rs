//! Apple Events sent straight to a running app, addressed by its process id,
//! with `NSAppleEventDescriptor` (no AppleScript). Callers wrap each use in
//! an autorelease pool.
//!
//! Addressing the app by process id means an event can never launch it: if
//! the app has quit, the send fails with -600 (procNotFound).
//!
//! Some methods are called through `msg_send!` because their generated
//! bindings need the objc2-core-services crate, which the project does not
//! otherwise use. Four-char codes (`AEEventClass`, `AEKeyword`, `DescType`…)
//! are `u32`.

use std::time::Duration;

use objc2::rc::Retained;
use objc2::{msg_send, ClassType};
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventSendOptions, NSString};

pub type FourCc = u32;

pub const fn four_cc(code: &[u8; 4]) -> FourCc {
    u32::from_be_bytes(*code)
}

/// A four-char code as text, for logs: `kPSP`.
pub fn four_cc_text(code: FourCc) -> String {
    String::from_utf8_lossy(&code.to_be_bytes()).into_owned()
}

// AEDataModel.h, AERegistry.h, AEObjects.h.
const KEY_DIRECT_OBJECT: FourCc = four_cc(b"----");
const KEY_AE_DATA: FourCc = four_cc(b"data");
const KEY_ERROR_NUMBER: FourCc = four_cc(b"errn");
const KEY_ERROR_STRING: FourCc = four_cc(b"errs");
const KEY_AE_DESIRED_CLASS: FourCc = four_cc(b"want");
const KEY_AE_CONTAINER: FourCc = four_cc(b"from");
const KEY_AE_KEY_FORM: FourCc = four_cc(b"form");
const KEY_AE_KEY_DATA: FourCc = four_cc(b"seld");
/// `cProperty` (desired class) and `formPropertyID` (key form) share a code.
const PROPERTY: FourCc = four_cc(b"prop");
const TYPE_OBJECT_SPECIFIER: FourCc = four_cc(b"obj ");
pub const TYPE_SINT32: FourCc = four_cc(b"long");
pub const TYPE_IEEE64: FourCc = four_cc(b"doub");
pub const TYPE_ENUMERATED: FourCc = four_cc(b"enum");
pub const TYPE_BOOLEAN: FourCc = four_cc(b"bool");
const CORE_SUITE: FourCc = four_cc(b"core");
const GET_DATA: FourCc = four_cc(b"getd");
const SET_DATA: FourCc = four_cc(b"setd");
const AUTO_GENERATE_RETURN_ID: i16 = -1;
const ANY_TRANSACTION_ID: i32 = 0;

/// An Apple Event error: the OSStatus (`-1743`, `-1712`…) and a message for
/// the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AeError {
    pub code: i64,
    pub message: String,
}

/// Process id of the running app with this bundle id. Never launches anything.
pub fn running_pid(bundle_id: &str) -> Option<i32> {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(bundle_id))
        .iter()
        .filter(|app| !app.isTerminated())
        .map(|app| app.processIdentifier())
        .find(|&pid| pid > 0)
}

/// `AEDesc` (AEDataModel.h), for the C calls below.
#[repr(C)]
struct AeDesc {
    descriptor_type: FourCc,
    data_handle: *mut std::ffi::c_void,
}

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn AECreateDesc(type_code: FourCc, data: *const std::ffi::c_void, size: isize, result: *mut AeDesc) -> i16;
    fn AEDisposeDesc(desc: *mut AeDesc) -> i16;
    fn AEDeterminePermissionToAutomateTarget(target: *const AeDesc, class: FourCc, id: FourCc, ask_user: u8) -> i32;
}

const TYPE_KERNEL_PROCESS_ID: FourCc = four_cc(b"kpid");
const TYPE_WILDCARD: FourCc = four_cc(b"****");

/// Whether this process may send Apple Events to the app `pid` (the
/// Automation permission), without asking the user: `0` allowed, `-1743`
/// refused, `-1744` not asked yet, `-600` the app is gone.
pub fn automation_permission(pid: i32) -> i32 {
    let mut target = AeDesc { descriptor_type: 0, data_handle: std::ptr::null_mut() };
    // SAFETY: `pid` outlives the call that copies it; the descriptor is
    // disposed of once used. `ask_user` is false: the call does not block on
    // a prompt.
    unsafe {
        let created = AECreateDesc(
            TYPE_KERNEL_PROCESS_ID,
            (&raw const pid).cast(),
            std::mem::size_of::<i32>() as isize,
            &mut target,
        );
        if created != 0 {
            return i32::from(created);
        }
        let status = AEDeterminePermissionToAutomateTarget(&target, TYPE_WILDCARD, TYPE_WILDCARD, 0);
        AEDisposeDesc(&mut target);
        status
    }
}

/// A running app, addressed by process id.
pub struct App {
    target: Retained<NSAppleEventDescriptor>,
    timeout: Duration,
}

impl App {
    /// `timeout` bounds each event (Apple's default is 2 min).
    pub fn new(pid: i32, timeout: Duration) -> Self {
        Self { target: NSAppleEventDescriptor::descriptorWithProcessIdentifier(pid), timeout }
    }

    /// This very process, for tests.
    #[cfg(test)]
    fn current_process(timeout: Duration) -> Self {
        Self { target: NSAppleEventDescriptor::currentProcessDescriptor(), timeout }
    }

    /// Gets a property. `path` goes from the application down: `[pTrk, pnam]`
    /// is `name of current track`.
    pub fn get(&self, path: &[FourCc]) -> Result<Retained<NSAppleEventDescriptor>, AeError> {
        let specifier = property_specifier(path)?;
        let event = self.event(CORE_SUITE, GET_DATA);
        set_param(&event, KEY_DIRECT_OBJECT, &specifier);
        let reply = self.send(&event)?;
        param(&reply, KEY_DIRECT_OBJECT).ok_or_else(|| AeError {
            code: 0,
            message: format!("no value in the reply to get {}", path_text(path)),
        })
    }

    /// Sets a property.
    pub fn set(&self, path: &[FourCc], value: &NSAppleEventDescriptor) -> Result<(), AeError> {
        let specifier = property_specifier(path)?;
        let event = self.event(CORE_SUITE, SET_DATA);
        set_param(&event, KEY_DIRECT_OBJECT, &specifier);
        set_param(&event, KEY_AE_DATA, value);
        self.send(&event).map(drop)
    }

    /// Sends a command without parameters, such as Spotify's `playpause`.
    pub fn command(&self, class: FourCc, id: FourCc) -> Result<(), AeError> {
        self.send(&self.event(class, id)).map(drop)
    }

    fn event(&self, class: FourCc, id: FourCc) -> Retained<NSAppleEventDescriptor> {
        // SAFETY: argument types match the declaration; the result is never nil.
        unsafe {
            msg_send![
                NSAppleEventDescriptor::class(),
                appleEventWithEventClass: class,
                eventID: id,
                targetDescriptor: &*self.target,
                returnID: AUTO_GENERATE_RETURN_ID,
                transactionID: ANY_TRANSACTION_ID
            ]
        }
    }

    /// Sends and waits for the reply. Errors come either from the send
    /// (permission, timeout, no such process) or from the app, in the reply.
    fn send(&self, event: &NSAppleEventDescriptor) -> Result<Retained<NSAppleEventDescriptor>, AeError> {
        let reply = event
            .sendEventWithOptions_timeout_error(
                NSAppleEventSendOptions::DefaultOptions,
                self.timeout.as_secs_f64(),
            )
            .map_err(|error| AeError {
                code: error.code() as i64,
                message: error.localizedDescription().to_string(),
            })?;
        match param(&reply, KEY_ERROR_NUMBER).map(|number| number.int32Value()) {
            Some(code) if code != 0 => Err(AeError {
                code: code.into(),
                message: param(&reply, KEY_ERROR_STRING)
                    .and_then(|text| text.stringValue())
                    .map_or_else(|| "error in the reply".to_owned(), |text| text.to_string()),
            }),
            _ => Ok(reply),
        }
    }
}

/// `property p_n of … of property p_1 of application`, as an object specifier.
fn property_specifier(path: &[FourCc]) -> Result<Retained<NSAppleEventDescriptor>, AeError> {
    let mut specifier = NSAppleEventDescriptor::nullDescriptor();
    for &property in path {
        let record = NSAppleEventDescriptor::recordDescriptor();
        set_key(&record, KEY_AE_DESIRED_CLASS, &NSAppleEventDescriptor::descriptorWithTypeCode(PROPERTY));
        set_key(&record, KEY_AE_CONTAINER, &specifier);
        set_key(&record, KEY_AE_KEY_FORM, &NSAppleEventDescriptor::descriptorWithEnumCode(PROPERTY));
        set_key(&record, KEY_AE_KEY_DATA, &NSAppleEventDescriptor::descriptorWithTypeCode(property));
        specifier = coerce(&record, TYPE_OBJECT_SPECIFIER).ok_or_else(|| AeError {
            code: 0,
            message: format!("cannot build the specifier for {}", path_text(path)),
        })?;
    }
    Ok(specifier)
}

fn path_text(path: &[FourCc]) -> String {
    path.iter().map(|&code| four_cc_text(code)).collect::<Vec<_>>().join(" of ")
}

/// Converts a descriptor locally (no event is sent), e.g. to `TYPE_SINT32`.
pub fn coerce(descriptor: &NSAppleEventDescriptor, to: FourCc) -> Option<Retained<NSAppleEventDescriptor>> {
    // SAFETY: `DescType` is a `u32`; the method returns nil when it cannot coerce.
    unsafe { msg_send![descriptor, coerceToDescriptorType: to] }
}

fn set_param(event: &NSAppleEventDescriptor, keyword: FourCc, value: &NSAppleEventDescriptor) {
    // SAFETY: `AEKeyword` is a `u32`.
    unsafe { msg_send![event, setParamDescriptor: value, forKeyword: keyword] }
}

fn param(event: &NSAppleEventDescriptor, keyword: FourCc) -> Option<Retained<NSAppleEventDescriptor>> {
    // SAFETY: `AEKeyword` is a `u32`; nil when the parameter is absent.
    unsafe { msg_send![event, paramDescriptorForKeyword: keyword] }
}

fn set_key(record: &NSAppleEventDescriptor, keyword: FourCc, value: &NSAppleEventDescriptor) {
    // SAFETY: `AEKeyword` is a `u32`.
    unsafe { msg_send![record, setDescriptor: value, forKeyword: keyword] }
}

#[cfg(test)]
fn key(record: &NSAppleEventDescriptor, keyword: FourCc) -> Option<Retained<NSAppleEventDescriptor>> {
    // SAFETY: `AEKeyword` is a `u32`; nil when the key is absent.
    unsafe { msg_send![record, descriptorForKeyword: keyword] }
}

#[cfg(test)]
fn descriptor_type(descriptor: &NSAppleEventDescriptor) -> FourCc {
    // SAFETY: `DescType` is a `u32`.
    unsafe { msg_send![descriptor, descriptorType] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::rc::autoreleasepool;

    #[test]
    fn four_char_codes_are_big_endian() {
        assert_eq!(four_cc(b"core"), 0x636F_7265);
        assert_eq!(four_cc_text(four_cc(b"kPSP")), "kPSP");
    }

    #[test]
    fn an_app_that_does_not_exist_has_no_pid() {
        autoreleasepool(|_| assert_eq!(running_pid("io.github.pesauvage.tinydial.no-such-app"), None));
    }

    #[test]
    fn builds_a_nested_property_specifier() {
        autoreleasepool(|_| {
            let name = property_specifier(&[four_cc(b"pTrk"), four_cc(b"pnam")]).unwrap();
            assert_eq!(descriptor_type(&name), TYPE_OBJECT_SPECIFIER);
            let field = |spec: &NSAppleEventDescriptor, keyword| key(spec, keyword).unwrap();
            assert_eq!(field(&name, KEY_AE_DESIRED_CLASS).typeCodeValue(), PROPERTY);
            assert_eq!(field(&name, KEY_AE_KEY_FORM).enumCodeValue(), PROPERTY);
            assert_eq!(field(&name, KEY_AE_KEY_DATA).typeCodeValue(), four_cc(b"pnam"));

            let track = field(&name, KEY_AE_CONTAINER);
            assert_eq!(descriptor_type(&track), TYPE_OBJECT_SPECIFIER);
            assert_eq!(field(&track, KEY_AE_KEY_DATA).typeCodeValue(), four_cc(b"pTrk"));
            assert_eq!(descriptor_type(&field(&track, KEY_AE_CONTAINER)), four_cc(b"null"));
        });
    }

    #[test]
    fn coerces_values_locally() {
        autoreleasepool(|_| {
            let number = NSAppleEventDescriptor::descriptorWithString(&NSString::from_str("42"));
            assert_eq!(coerce(&number, TYPE_SINT32).unwrap().int32Value(), 42);
            let text = NSAppleEventDescriptor::descriptorWithString(&NSString::from_str("loud"));
            assert!(coerce(&text, TYPE_SINT32).is_none());
            let flag = NSAppleEventDescriptor::descriptorWithBoolean(1);
            assert_eq!(coerce(&flag, TYPE_BOOLEAN).unwrap().booleanValue(), 1);
            let zero = NSAppleEventDescriptor::descriptorWithInt32(0);
            assert_eq!(coerce(&zero, TYPE_BOOLEAN).unwrap().booleanValue(), 0);
        });
    }

    #[test]
    fn reports_the_error_of_an_unhandled_event() {
        // Sent to this test process, which has no handler: nothing leaves it.
        let error = std::thread::spawn(|| {
            autoreleasepool(|_| {
                App::current_process(Duration::from_secs(1)).get(&[four_cc(b"pVol")]).unwrap_err()
            })
        })
        .join()
        .unwrap();
        assert_eq!(error.code, -1708, "{error:?}"); // errAEEventNotHandled
    }
}
