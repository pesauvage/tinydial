//! Software key repeat for Volume ± (SPEC §4 *Volume ±*).
//!
//! A held global shortcut gives one `Pressed` then one `Released`, without
//! any repeat from the OS: macOS does not repeat hot keys, and the plugin
//! polls a Windows hot key every 50 ms to report its release, and drops
//! Windows' repeats while the key looks held (patched `global-hotkey`, see
//! `vendor/`). A tap that comes sooner than any repeat could (a rotary knob)
//! arrives as a release then a new press. Tinydial therefore repeats Volume ±
//! itself, with the user's keyboard delay and rate (never faster than
//! [`FASTEST`]), until:
//! - the shortcut is released;
//! - one of its modifiers is released (neither OS reports it: checked
//!   before each repeat);
//! - another shortcut is pressed;
//! - or 10 s have passed (safety stop, in case a release is lost).
//!
//! A `Pressed` for the held action while its repeat runs is an OS repeat and
//! is ignored.
//!
//! Windows hides the key state from Tinydial when an elevated window has the
//! focus (UIPI: `GetAsyncKeyState` reads 0 for every key): the plugin then
//! reports the release at once, and passes Windows' own repeats as new
//! presses (patched `global-hotkey`, see `vendor/`). A press whose modifiers
//! read as released is such a press: no timer then, the OS repeats drive the
//! volume, never faster than [`FASTEST`]; for the other actions, a held key
//! counts once.
//!
//! [`Repeater`] holds the logic with time passed in, for the tests;
//! [`Dispatcher`] runs it, with one timer thread per hold.

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tauri_plugin_global_shortcut::{Modifiers, ShortcutState};
use tracing::{debug, info, warn};

use super::{Action, ActionEvent, KeyState};

/// Safety stop: a repeat never lasts longer than this.
pub const MAX_HOLD: Duration = Duration::from_secs(10);
/// Floor for the repeat interval, so that a zero setting cannot spin.
const MIN_INTERVAL: Duration = Duration::from_millis(30);
/// The volume never repeats faster than this, whatever the keyboard
/// settings: the Mac's default rate (12 a second), so that both systems
/// behave the same. Windows' default (30 a second) was too fast for the
/// volume (user, C1 on the PC).
pub const FASTEST: Duration = Duration::from_micros(83_333);
/// Margin for the jitter of Windows' repeats, when they drive the volume.
const JITTER: Duration = Duration::from_millis(10);

/// Delay before the first repeat, then interval between repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepeatTiming {
    pub delay: Duration,
    pub interval: Duration,
}

impl RepeatTiming {
    pub fn new(delay: Duration, interval: Duration) -> Self {
        Self {
            delay,
            interval: interval.max(MIN_INTERVAL),
        }
    }

    /// The user's keyboard settings (System Settings → Keyboard on macOS:
    /// `NSEvent.keyRepeatDelay` and `keyRepeatInterval`; Control Panel →
    /// Keyboard on Windows).
    /// Capped at [`FASTEST`].
    pub fn current() -> Self {
        platform::timing().capped()
    }

    /// The same, never faster than [`FASTEST`].
    pub fn capped(self) -> Self {
        Self {
            interval: self.interval.max(FASTEST),
            ..self
        }
    }

    /// Windows' « Repeat delay » (0–3: 250 ms to 1 s, `SPI_GETKEYBOARDDELAY`)
    /// and « Repeat rate » (0–31: about 2.5 to 30 repeats a second,
    /// `SPI_GETKEYBOARDSPEED`), as documented.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn from_windows_settings(delay: u32, speed: u32) -> Self {
        let delay = Duration::from_millis(250 * (u64::from(delay.min(3)) + 1));
        let per_second = 2.5 + f64::from(speed.min(31)) * (30.0 - 2.5) / 31.0;
        Self::new(delay, Duration::from_secs_f64(1.0 / per_second))
    }
}

/// What to do with a key event from the OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Pass it on to the handler.
    Forward,
    /// Pass the press on, then repeat it: the value identifies the hold.
    ForwardAndRepeat(u64),
    /// Drop it: an OS repeat of the key that is already repeating.
    Ignore,
}

/// What the repeat timer of a hold does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    /// Send a repeat now.
    Fire(Action),
    /// Nothing to do before this instant.
    WaitUntil(Instant),
    /// The repeat stopped by itself.
    Stopped(Action, StopReason),
    /// The hold is over (released, or replaced by another press).
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    ModifierReleased,
    SafetyStop,
}

impl fmt::Display for StopReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            StopReason::ModifierReleased => "a modifier was released",
            StopReason::SafetyStop => "safety stop after 10 s",
        })
    }
}

#[derive(Debug)]
struct Hold {
    id: u64,
    action: Action,
    /// The shortcut's modifiers, which must stay down.
    modifiers: Modifiers,
    started: Instant,
    next: Instant,
    interval: Duration,
}

/// The last press read with the key state hidden.
#[derive(Debug)]
struct Hidden {
    action: Action,
    /// The last press, passed on or not.
    pressed: Instant,
    /// The last press passed on.
    passed: Instant,
}

/// The repeat logic, without threads or clocks.
#[derive(Debug, Default)]
pub struct Repeater {
    hold: Option<Hold>,
    last_id: u64,
    hidden: Option<Hidden>,
}

/// Whether the key state is hidden from Tinydial: a shortcut with modifiers
/// was just pressed, and none of them reads as held.
pub fn key_state_hidden(modifiers: Modifiers, held: Option<Modifiers>) -> bool {
    !modifiers.is_empty() && held.is_some_and(|held| !held.intersects(modifiers))
}

impl Repeater {
    /// A shortcut event from the OS. `modifiers` are the shortcut's own;
    /// `timing` is used when a repeat starts.
    pub fn on_key(
        &mut self,
        action: Action,
        modifiers: Modifiers,
        state: ShortcutState,
        now: Instant,
        timing: RepeatTiming,
    ) -> Decision {
        match state {
            ShortcutState::Pressed => {
                self.hidden = None;
                if self.hold.as_ref().is_some_and(|hold| hold.action == action) {
                    return Decision::Ignore;
                }
                // Like a keyboard: a new key stops the one that was repeating.
                self.hold = None;
                if !action.repeats() {
                    return Decision::Forward;
                }
                self.last_id += 1;
                self.hold = Some(Hold {
                    id: self.last_id,
                    action,
                    modifiers,
                    started: now,
                    next: now + timing.delay,
                    interval: timing.interval,
                });
                Decision::ForwardAndRepeat(self.last_id)
            }
            ShortcutState::Released => {
                if self.hold.as_ref().is_some_and(|hold| hold.action == action) {
                    self.hold = None;
                }
                Decision::Forward
            }
        }
    }

    /// A press read with the key state hidden: Windows' repeats come as
    /// presses, and no release tells when the key goes up. The volume passes
    /// at most every [`FASTEST`] (less a margin for the jitter of the OS
    /// repeats); another action passes only after a gap longer than the
    /// keyboard delay, so that a held key counts once.
    pub fn on_hidden_press(&mut self, action: Action, now: Instant, timing: RepeatTiming) -> Decision {
        self.hold = None;
        let previous = self.hidden.take().filter(|hidden| hidden.action == action);
        let passes = match &previous {
            None => true,
            Some(hidden) if action.repeats() => now.saturating_duration_since(hidden.passed) + JITTER >= FASTEST,
            Some(hidden) => now.saturating_duration_since(hidden.pressed) > timing.delay + JITTER * 10,
        };
        self.hidden = Some(Hidden {
            action,
            pressed: now,
            passed: if passes { now } else { previous.map_or(now, |hidden| hidden.passed) },
        });
        if passes {
            Decision::Forward
        } else {
            Decision::Ignore
        }
    }

    /// Called by the timer of hold `id`. `held_modifiers` reads the modifiers
    /// that are down right now (`None`: unknown, taken as held); it is only
    /// called when a repeat is due.
    pub fn tick(
        &mut self,
        id: u64,
        now: Instant,
        held_modifiers: impl FnOnce() -> Option<Modifiers>,
    ) -> Tick {
        let Some(hold) = self.hold.as_mut().filter(|hold| hold.id == id) else {
            return Tick::Ended;
        };
        let action = hold.action;
        let safety_stop = hold.started + MAX_HOLD;
        if now >= safety_stop {
            self.hold = None;
            return Tick::Stopped(action, StopReason::SafetyStop);
        }
        if now < hold.next {
            return Tick::WaitUntil(hold.next.min(safety_stop));
        }
        if held_modifiers().is_some_and(|held| !held.contains(hold.modifiers)) {
            self.hold = None;
            return Tick::Stopped(action, StopReason::ModifierReleased);
        }
        // From the planned time, so that a timer rounded up to the OS tick
        // (15.6 ms on Windows) keeps the average rate; but at least half an
        // interval from now, so that a late timer never fires a burst to
        // catch up.
        hold.next = (hold.next + hold.interval).max(now + hold.interval / 2);
        Tick::Fire(action)
    }

    /// Ends the current hold, if any.
    pub fn stop(&mut self) {
        self.hold = None;
        self.hidden = None;
    }
}

type Handler = Box<dyn Fn(ActionEvent) + Send + Sync>;

/// Turns OS shortcut events into [`ActionEvent`]s, with the repeat.
pub struct Dispatcher {
    repeater: Mutex<Repeater>,
    /// Wakes the timer thread early when its hold ends.
    wake: Condvar,
    handler: Handler,
    timing: fn() -> RepeatTiming,
    held_modifiers: fn() -> Option<Modifiers>,
}

impl Dispatcher {
    pub fn new(handler: impl Fn(ActionEvent) + Send + Sync + 'static) -> Arc<Self> {
        Self::with_system(Box::new(handler), RepeatTiming::current, platform::held_modifiers)
    }

    fn with_system(
        handler: Handler,
        timing: fn() -> RepeatTiming,
        held_modifiers: fn() -> Option<Modifiers>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repeater: Mutex::new(Repeater::default()),
            wake: Condvar::new(),
            handler,
            timing,
            held_modifiers,
        })
    }

    /// A shortcut event from the plugin (on the main thread).
    pub fn on_key(self: &Arc<Self>, action: Action, modifiers: Modifiers, state: ShortcutState) {
        let hidden = state == ShortcutState::Pressed && key_state_hidden(modifiers, (self.held_modifiers)());
        let timing = if state == ShortcutState::Pressed && (hidden || action.repeats()) {
            (self.timing)()
        } else {
            RepeatTiming::new(Duration::ZERO, Duration::ZERO)
        };
        let decision = if hidden {
            debug!("{action}: key state hidden (an elevated window has the focus?)");
            self.lock().on_hidden_press(action, Instant::now(), timing)
        } else {
            self.lock().on_key(action, modifiers, state, Instant::now(), timing)
        };
        // A released or replaced hold ends its timer thread now.
        self.wake.notify_all();

        let state = match state {
            ShortcutState::Pressed => KeyState::Pressed,
            ShortcutState::Released => KeyState::Released,
        };
        match decision {
            Decision::Ignore if hidden => debug!("{action}: repeat from Windows ignored, too soon"),
            Decision::Ignore => debug!("{action}: repeated press ignored, already repeating"),
            Decision::Forward => (self.handler)(ActionEvent { action, state }),
            Decision::ForwardAndRepeat(id) => {
                (self.handler)(ActionEvent { action, state });
                let this = Arc::clone(self);
                let spawned = std::thread::Builder::new()
                    .name("key-repeat".into())
                    .spawn(move || this.run_repeat(id));
                if let Err(e) = spawned {
                    warn!("{action}: cannot start the key repeat: {e}");
                }
            }
        }
    }

    /// Ends any repeat in progress (before the shortcuts are re-registered).
    pub fn stop_repeat(&self) {
        self.lock().stop();
        self.wake.notify_all();
    }

    /// The timer thread of hold `id`: sends repeats until the hold ends.
    fn run_repeat(&self, id: u64) {
        let mut repeater = self.lock();
        loop {
            let now = Instant::now();
            match repeater.tick(id, now, self.held_modifiers) {
                Tick::Fire(action) => {
                    drop(repeater);
                    (self.handler)(ActionEvent { action, state: KeyState::Repeated });
                    repeater = self.lock();
                }
                Tick::WaitUntil(deadline) => {
                    let timeout = deadline.saturating_duration_since(now);
                    repeater = self
                        .wake
                        .wait_timeout(repeater, timeout)
                        .map(|(guard, _)| guard)
                        .unwrap_or_else(|poisoned| poisoned.into_inner().0);
                }
                Tick::Stopped(action, reason) => {
                    info!("{action}: repeat stopped, {reason}");
                    return;
                }
                Tick::Ended => return,
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Repeater> {
        self.repeater.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::time::Duration;

    use objc2_app_kit::{NSEvent, NSEventModifierFlags};
    use tauri_plugin_global_shortcut::Modifiers;

    use super::RepeatTiming;

    /// Measured with the default settings: 500 ms, then about 87 ms.
    pub fn timing() -> RepeatTiming {
        let seconds = |value: f64, fallback: u64| {
            Duration::try_from_secs_f64(value).unwrap_or(Duration::from_millis(fallback))
        };
        RepeatTiming::new(
            seconds(NSEvent::keyRepeatDelay(), 500),
            seconds(NSEvent::keyRepeatInterval(), 83),
        )
    }

    pub fn held_modifiers() -> Option<Modifiers> {
        let flags = NSEvent::modifierFlags_class();
        let mut held = Modifiers::empty();
        for (flag, modifier) in [
            (NSEventModifierFlags::Control, Modifiers::CONTROL),
            (NSEventModifierFlags::Option, Modifiers::ALT),
            (NSEventModifierFlags::Command, Modifiers::SUPER),
            (NSEventModifierFlags::Shift, Modifiers::SHIFT),
        ] {
            if flags.contains(flag) {
                held |= modifier;
            }
        }
        Some(held)
    }
}

#[cfg(windows)]
mod platform {
    use std::time::Duration;

    use tauri_plugin_global_shortcut::Modifiers;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETKEYBOARDDELAY, SPI_GETKEYBOARDSPEED, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    use super::RepeatTiming;

    /// Read at each hold, so a change in the Control Panel applies at once.
    /// Windows' defaults (1 and 31) give 500 ms, then about 33 ms.
    pub fn timing() -> RepeatTiming {
        let read = |action, fallback: u32| {
            let mut value = fallback;
            let ok = unsafe {
                SystemParametersInfoW(action, 0, Some((&mut value as *mut u32).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
            };
            if ok.is_ok() {
                value
            } else {
                fallback
            }
        };
        let timing = RepeatTiming::from_windows_settings(read(SPI_GETKEYBOARDDELAY, 1), read(SPI_GETKEYBOARDSPEED, 31));
        if timing.interval < Duration::from_millis(1) {
            return RepeatTiming::new(Duration::from_millis(500), Duration::from_millis(33));
        }
        timing
    }

    /// The modifiers down right now (`GetAsyncKeyState`: the physical keys,
    /// whatever window has the focus).
    pub fn held_modifiers() -> Option<Modifiers> {
        let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) } as u16 & 0x8000 != 0;
        let mut held = Modifiers::empty();
        for (keys, modifier) in [
            (&[VK_CONTROL][..], Modifiers::CONTROL),
            (&[VK_MENU][..], Modifiers::ALT),
            (&[VK_SHIFT][..], Modifiers::SHIFT),
            (&[VK_LWIN, VK_RWIN][..], Modifiers::SUPER),
        ] {
            if keys.iter().any(|&key| down(key)) {
                held |= modifier;
            }
        }
        Some(held)
    }
}

/// Other systems (out of scope, SPEC §1): a fixed timing, and modifiers
/// unknown (taken as held).
#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    use std::time::Duration;

    use tauri_plugin_global_shortcut::Modifiers;

    use super::RepeatTiming;

    pub fn timing() -> RepeatTiming {
        RepeatTiming::new(Duration::from_millis(500), Duration::from_millis(33))
    }

    pub fn held_modifiers() -> Option<Modifiers> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const HYPER: Modifiers = Modifiers::CONTROL.union(Modifiers::ALT).union(Modifiers::SUPER);
    const DELAY: Duration = Duration::from_millis(500);
    const INTERVAL: Duration = Duration::from_millis(87);

    fn timing() -> RepeatTiming {
        RepeatTiming::new(DELAY, INTERVAL)
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn held() -> Option<Modifiers> {
        Some(HYPER)
    }

    /// A repeater with Volume + pressed at `t0`; returns the hold id.
    fn press_volume_up(repeater: &mut Repeater, t0: Instant) -> u64 {
        match repeater.on_key(Action::VolumeUp, HYPER, ShortcutState::Pressed, t0, timing()) {
            Decision::ForwardAndRepeat(id) => id,
            other => panic!("expected a repeat, got {other:?}"),
        }
    }

    #[test]
    fn repeats_after_the_delay_then_at_the_interval() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);

        assert_eq!(repeater.tick(id, t0, held), Tick::WaitUntil(t0 + DELAY));
        assert_eq!(repeater.tick(id, t0 + ms(499), held), Tick::WaitUntil(t0 + DELAY));
        assert_eq!(repeater.tick(id, t0 + DELAY, held), Tick::Fire(Action::VolumeUp));
        let second = t0 + DELAY + INTERVAL;
        assert_eq!(repeater.tick(id, t0 + DELAY, held), Tick::WaitUntil(second));
        assert_eq!(repeater.tick(id, second, held), Tick::Fire(Action::VolumeUp));
        assert_eq!(repeater.tick(id, second, held), Tick::WaitUntil(second + INTERVAL));
    }

    #[test]
    fn a_late_timer_does_not_fire_a_burst() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        let late = t0 + DELAY + ms(300);
        assert_eq!(repeater.tick(id, late, held), Tick::Fire(Action::VolumeUp));
        assert_eq!(repeater.tick(id, late, held), Tick::WaitUntil(late + INTERVAL / 2));
    }

    #[test]
    fn a_timer_rounded_up_keeps_the_average_rate() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        // Windows wakes the timer at the next 15.6 ms tick: up to 15 ms late.
        let first = t0 + DELAY + ms(15);
        assert_eq!(repeater.tick(id, first, held), Tick::Fire(Action::VolumeUp));
        let planned = t0 + DELAY + INTERVAL;
        assert_eq!(repeater.tick(id, first, held), Tick::WaitUntil(planned));
        assert_eq!(repeater.tick(id, planned + ms(15), held), Tick::Fire(Action::VolumeUp));
        assert_eq!(repeater.tick(id, planned + ms(15), held), Tick::WaitUntil(planned + INTERVAL));
    }

    #[test]
    fn release_stops_the_repeat() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        assert_eq!(repeater.tick(id, t0 + DELAY, held), Tick::Fire(Action::VolumeUp));

        let released = repeater.on_key(Action::VolumeUp, HYPER, ShortcutState::Released, t0 + ms(550), timing());
        assert_eq!(released, Decision::Forward);
        assert_eq!(repeater.tick(id, t0 + ms(600), held), Tick::Ended);
    }

    #[test]
    fn release_before_the_delay_means_no_repeat() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        repeater.on_key(Action::VolumeUp, HYPER, ShortcutState::Released, t0 + ms(120), timing());
        assert_eq!(repeater.tick(id, t0 + DELAY, held), Tick::Ended);
    }

    #[test]
    fn releasing_a_modifier_stops_the_repeat() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        assert_eq!(repeater.tick(id, t0 + DELAY, held), Tick::Fire(Action::VolumeUp));

        let without_option = || Some(Modifiers::CONTROL | Modifiers::SUPER);
        assert_eq!(
            repeater.tick(id, t0 + DELAY + INTERVAL, without_option),
            Tick::Stopped(Action::VolumeUp, StopReason::ModifierReleased)
        );
        assert_eq!(repeater.tick(id, t0 + DELAY + INTERVAL * 2, held), Tick::Ended);
    }

    #[test]
    fn modifiers_are_read_only_when_a_repeat_is_due() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        let never = || -> Option<Modifiers> { panic!("modifiers read while waiting") };
        assert_eq!(repeater.tick(id, t0 + ms(100), never), Tick::WaitUntil(t0 + DELAY));
    }

    #[test]
    fn extra_or_unknown_modifiers_keep_repeating() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        let with_shift = || Some(HYPER | Modifiers::SHIFT);
        assert_eq!(repeater.tick(id, t0 + DELAY, with_shift), Tick::Fire(Action::VolumeUp));
        assert_eq!(repeater.tick(id, t0 + DELAY + INTERVAL, || None), Tick::Fire(Action::VolumeUp));
    }

    #[test]
    fn safety_stop_after_10_seconds() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);

        let mut now = t0;
        let mut fired = 0;
        let stopped = loop {
            match repeater.tick(id, now, held) {
                Tick::Fire(_) => fired += 1,
                Tick::WaitUntil(deadline) => now = deadline,
                other => break other,
            }
        };
        assert_eq!(stopped, Tick::Stopped(Action::VolumeUp, StopReason::SafetyStop));
        assert_eq!(now, t0 + MAX_HOLD);
        // One repeat at 500 ms, then one every 87 ms until 10 s.
        assert_eq!(fired, 1 + (9500 - 1) / 87);
        assert_eq!(repeater.tick(id, now + INTERVAL, held), Tick::Ended);
    }

    #[test]
    fn os_repeated_press_is_ignored_while_repeating() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        for at in [ms(30), ms(530), ms(560)] {
            let again = repeater.on_key(Action::VolumeUp, HYPER, ShortcutState::Pressed, t0 + at, timing());
            assert_eq!(again, Decision::Ignore, "at {at:?}");
            if at == ms(30) {
                // The schedule is not restarted by the ignored press.
                assert_eq!(repeater.tick(id, t0 + DELAY, held), Tick::Fire(Action::VolumeUp));
            }
        }
    }

    #[test]
    fn press_after_a_stopped_repeat_starts_again() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let id = press_volume_up(&mut repeater, t0);
        let none_held = || Some(Modifiers::empty());
        assert!(matches!(repeater.tick(id, t0 + DELAY, none_held), Tick::Stopped(..)));
        let again = repeater.on_key(Action::VolumeUp, HYPER, ShortcutState::Pressed, t0 + ms(800), timing());
        assert!(matches!(again, Decision::ForwardAndRepeat(new_id) if new_id != id));
    }

    #[test]
    fn another_key_stops_the_repeat() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let up = press_volume_up(&mut repeater, t0);

        let down = match repeater.on_key(Action::VolumeDown, HYPER, ShortcutState::Pressed, t0 + ms(600), timing()) {
            Decision::ForwardAndRepeat(id) => id,
            other => panic!("{other:?}"),
        };
        assert_eq!(repeater.tick(up, t0 + ms(600), held), Tick::Ended);
        // The late release of Volume + leaves Volume − repeating.
        let release_up = repeater.on_key(Action::VolumeUp, HYPER, ShortcutState::Released, t0 + ms(700), timing());
        assert_eq!(release_up, Decision::Forward);
        assert_eq!(repeater.tick(down, t0 + ms(1100), held), Tick::Fire(Action::VolumeDown));

        let play = repeater.on_key(Action::PlayPause, HYPER, ShortcutState::Pressed, t0 + ms(1200), timing());
        assert_eq!(play, Decision::Forward);
        assert_eq!(repeater.tick(down, t0 + ms(1300), held), Tick::Ended);
    }

    #[test]
    fn other_actions_never_repeat_nor_get_ignored() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        for action in [Action::PlayPause, Action::NextTrack, Action::PrevTrack] {
            for state in [ShortcutState::Pressed, ShortcutState::Pressed, ShortcutState::Released] {
                assert_eq!(repeater.on_key(action, HYPER, state, t0, timing()), Decision::Forward);
            }
        }
    }

    #[test]
    fn windows_keyboard_settings() {
        let defaults = RepeatTiming::from_windows_settings(1, 31);
        assert_eq!(defaults.delay, ms(500));
        assert_eq!(defaults.interval.as_millis(), 33);
        let slowest = RepeatTiming::from_windows_settings(3, 0);
        assert_eq!((slowest.delay, slowest.interval), (ms(1000), ms(400)));
        assert_eq!(RepeatTiming::from_windows_settings(0, 15).delay, ms(250));
        assert_eq!(RepeatTiming::from_windows_settings(9, 99), RepeatTiming::from_windows_settings(3, 31), "clamped");
    }

    #[test]
    fn current_timing_is_capped_at_the_macs_default_rate() {
        let windows_defaults = RepeatTiming::from_windows_settings(1, 31).capped();
        assert_eq!((windows_defaults.delay, windows_defaults.interval), (ms(500), FASTEST));
        let slowest = RepeatTiming::from_windows_settings(3, 0).capped();
        assert_eq!(slowest.interval, ms(400), "slower settings are kept");
        assert_eq!(RepeatTiming::current().interval.max(FASTEST), RepeatTiming::current().interval);
    }

    #[test]
    fn interval_has_a_floor() {
        assert_eq!(RepeatTiming::new(DELAY, Duration::ZERO).interval, MIN_INTERVAL);
        assert_eq!(RepeatTiming::new(DELAY, INTERVAL).interval, INTERVAL);
    }

    #[test]
    fn hidden_key_state_is_read_from_the_modifiers() {
        assert!(key_state_hidden(HYPER, Some(Modifiers::empty())));
        assert!(!key_state_hidden(HYPER, Some(Modifiers::CONTROL)));
        assert!(!key_state_hidden(HYPER, None), "unknown: taken as held");
        assert!(!key_state_hidden(Modifiers::empty(), Some(Modifiers::empty())), "no modifier to read");
    }

    /// Windows' repeats (500 ms, then every 33 ms) with the key state hidden:
    /// the volume follows them, never faster than `FASTEST`.
    #[test]
    fn hidden_volume_follows_the_os_repeats_at_most_at_the_fastest_rate() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let windows = RepeatTiming::new(DELAY, ms(33));
        let mut passed = Vec::new();
        for at in std::iter::once(0).chain((0..12).map(|n| 500 + n * 33)) {
            if repeater.on_hidden_press(Action::VolumeUp, t0 + ms(at), windows) == Decision::Forward {
                passed.push(at);
            }
            // The plugin reports the release at once: it changes nothing.
            repeater.on_key(Action::VolumeUp, HYPER, ShortcutState::Released, t0 + ms(at + 1), windows);
        }
        assert_eq!(passed, [0, 500, 599, 698, 797]);
    }

    #[test]
    fn hidden_held_key_counts_once_for_other_actions() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        let windows = RepeatTiming::new(DELAY, ms(33));
        let press = |repeater: &mut Repeater, at| repeater.on_hidden_press(Action::NextTrack, t0 + ms(at), windows);
        assert_eq!(press(&mut repeater, 0), Decision::Forward);
        for at in (0..20).map(|n| 500 + n * 33) {
            assert_eq!(press(&mut repeater, at), Decision::Ignore, "repeat at {at} ms");
        }
        // Released, then pressed again a second later: a new press.
        assert_eq!(press(&mut repeater, 2_200), Decision::Forward);
    }

    #[test]
    fn hidden_press_of_another_action_passes_at_once() {
        let mut repeater = Repeater::default();
        let t0 = Instant::now();
        assert_eq!(repeater.on_hidden_press(Action::VolumeUp, t0, timing()), Decision::Forward);
        assert_eq!(repeater.on_hidden_press(Action::VolumeDown, t0 + ms(20), timing()), Decision::Forward);
        assert_eq!(repeater.on_hidden_press(Action::VolumeUp, t0 + ms(40), timing()), Decision::Forward);
    }

    /// The dispatcher sends no repeat of its own when the key state is hidden.
    #[test]
    fn dispatcher_does_not_repeat_when_the_key_state_is_hidden() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let dispatcher = Dispatcher::with_system(
            Box::new(move |event| tx.lock().unwrap().send(event).unwrap()),
            || RepeatTiming::new(Duration::from_millis(40), Duration::from_millis(30)),
            || Some(Modifiers::empty()),
        );
        dispatcher.on_key(Action::VolumeDown, HYPER, ShortcutState::Pressed);
        let first = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(first, ActionEvent { action: Action::VolumeDown, state: KeyState::Pressed });
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err(), "a repeat of its own");
    }

    /// The real threads, with short timings.
    #[test]
    fn dispatcher_sends_press_repeats_and_release() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let dispatcher = Dispatcher::with_system(
            Box::new(move |event| tx.lock().unwrap().send(event).unwrap()),
            || RepeatTiming::new(Duration::from_millis(40), Duration::from_millis(30)),
            held,
        );
        let event = |state| ActionEvent { action: Action::VolumeDown, state };
        let next = || rx.recv_timeout(Duration::from_secs(2)).unwrap();

        dispatcher.on_key(Action::VolumeDown, HYPER, ShortcutState::Pressed);
        assert_eq!(next(), event(KeyState::Pressed));
        assert_eq!(next(), event(KeyState::Repeated));
        assert_eq!(next(), event(KeyState::Repeated));
        dispatcher.on_key(Action::VolumeDown, HYPER, ShortcutState::Released);
        // A repeat may have been on its way when the release came.
        let mut after = next();
        while after == event(KeyState::Repeated) {
            after = next();
        }
        assert_eq!(after, event(KeyState::Released));
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err(), "repeat after the release");
    }
}
