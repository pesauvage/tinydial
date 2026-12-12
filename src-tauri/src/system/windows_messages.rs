//! Windows' power and session messages as [`SystemEvent`]s, without the
//! repeats: Windows says « resumed » twice when the user wakes the PC
//! (`PBT_APMRESUMEAUTOMATIC`, then `PBT_APMRESUMESUSPEND`), and a user switch
//! both locks the session and disconnects its console. Pure, so tested on
//! every OS.

use super::SystemEvent;

// `WM_POWERBROADCAST`'s `wParam`.
pub const PBT_APMSUSPEND: usize = 0x4;
pub const PBT_APMRESUMESUSPEND: usize = 0x7;
pub const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

// `WM_WTSSESSION_CHANGE`'s `wParam`.
pub const WTS_CONSOLE_CONNECT: usize = 0x1;
pub const WTS_CONSOLE_DISCONNECT: usize = 0x2;
pub const WTS_REMOTE_CONNECT: usize = 0x3;
pub const WTS_REMOTE_DISCONNECT: usize = 0x4;
pub const WTS_SESSION_LOCK: usize = 0x7;
pub const WTS_SESSION_UNLOCK: usize = 0x8;

/// What the messages told so far.
#[derive(Debug, Default)]
pub struct Decoder {
    asleep: bool,
    locked: bool,
}

impl Decoder {
    /// A `WM_POWERBROADCAST`.
    pub fn power(&mut self, kind: usize) -> Option<SystemEvent> {
        match kind {
            PBT_APMSUSPEND if !self.asleep => {
                self.asleep = true;
                Some(SystemEvent::Sleep)
            }
            // Always sent on resume, user or not: the wake.
            PBT_APMRESUMEAUTOMATIC => {
                self.asleep = false;
                Some(SystemEvent::Wake)
            }
            // Sent after it when the user woke the PC: a wake only if the
            // first one was missed.
            PBT_APMRESUMESUSPEND if self.asleep => {
                self.asleep = false;
                Some(SystemEvent::Wake)
            }
            _ => None,
        }
    }

    /// A `WM_WTSSESSION_CHANGE`.
    pub fn session(&mut self, kind: usize) -> Option<SystemEvent> {
        match kind {
            WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT if !self.locked => {
                self.locked = true;
                Some(SystemEvent::Lock)
            }
            WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT if self.locked => {
                self.locked = false;
                Some(SystemEvent::Unlock)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SystemEvent::*;

    #[test]
    fn one_sleep_and_one_wake_per_suspend() {
        let mut d = Decoder::default();
        assert_eq!(d.power(PBT_APMSUSPEND), Some(Sleep));
        assert_eq!(d.power(PBT_APMSUSPEND), None, "said once");
        assert_eq!(d.power(PBT_APMRESUMEAUTOMATIC), Some(Wake));
        assert_eq!(d.power(PBT_APMRESUMESUSPEND), None, "the user's resume repeats it");
        // A resume without the suspend (missed): still a wake.
        assert_eq!(d.power(PBT_APMRESUMEAUTOMATIC), Some(Wake));
        // Only the user's resume came: a wake.
        assert_eq!(d.power(PBT_APMSUSPEND), Some(Sleep));
        assert_eq!(d.power(PBT_APMRESUMESUSPEND), Some(Wake));
        assert_eq!(d.power(0xA), None, "PBT_POWERSETTINGCHANGE and others");
    }

    #[test]
    fn lock_and_user_switch_lock_once() {
        let mut d = Decoder::default();
        assert_eq!(d.session(WTS_SESSION_LOCK), Some(Lock));
        assert_eq!(d.session(WTS_CONSOLE_DISCONNECT), None, "a user switch: locked already");
        assert_eq!(d.session(WTS_CONSOLE_CONNECT), Some(Unlock), "back to this session");
        assert_eq!(d.session(WTS_SESSION_UNLOCK), None);
        assert_eq!(d.session(WTS_SESSION_UNLOCK), None, "unlocked already");
        assert_eq!(d.session(WTS_REMOTE_DISCONNECT), Some(Lock));
        assert_eq!(d.session(WTS_REMOTE_CONNECT), Some(Unlock));
        assert_eq!(d.session(0x5), None, "WTS_SESSION_LOGON and others");
    }
}
