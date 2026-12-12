//! Volume ± logic (SPEC §4 *Volume ±* and *Sonos*), as a pure state machine.
//!
//! The machine never does I/O and never reads the clock: every input carries
//! `now`, and every output is an [`Effect`] for the caller to carry out. One
//! machine serves one target; [`super`] explains how the integration drives it.
//!
//! Choices the spec leaves open:
//! - Presses are clamped one by one (a clamped walk), not as a sum: at 98 %,
//!   `+5 +5 −5` gives 95, where `clamp(98 + 5)` would swallow the `−5`. Without
//!   a bound in the way, both give `clamp(known_volume + pending_delta)`.
//! - Nothing is sent while a read or a write is in flight, nor before the
//!   first volume is known: a send built on a stale value would jump the
//!   volume. A send that came due meanwhile leaves as soon as the call returns.
//! - A burst (for the Sonos snapshot) ends after [`BURST_GAP`] without a press,
//!   so a held key, with its 500 ms repeat delay, stays one burst.
//! - A failure abandons the presses not yet sent.
//! - The tray menu's slider (SPEC §6) is a press to a value
//!   ([`VolumeMachine::press_to`]): it goes through the same debounce and
//!   OSD, and its value stays the target whatever a read brings meanwhile.

use std::time::{Duration, Instant};

/// Send this long after the last press…
pub const DEBOUNCE: Duration = Duration::from_millis(150);
/// …or at the latest this long after the first unsent press.
pub const CEILING: Duration = Duration::from_millis(300);
/// A known volume older than this is read again at the next press.
pub const STALE_AFTER: Duration = Duration::from_secs(2);
/// After a successful absolute write, the value sent beats any poll this long.
pub const AUTHORITY_WINDOW: Duration = Duration::from_secs(3);
/// A press after this much quiet starts a new burst (new Sonos snapshot).
pub const BURST_GAP: Duration = Duration::from_secs(2);

/// How a target's volume is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeMode {
    /// Local Spotify app and Spotify Web API: absolute writes, and the value
    /// written beats polls for [`AUTHORITY_WINDOW`].
    Absolute,
    /// Sonos group volume: `SnapshotGroupVolume` before the first send of a
    /// burst, then `SetRelativeGroupVolume`, whose `NewVolume` becomes the
    /// known volume. No authority window.
    Relative,
}

/// A volume write for the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeWrite {
    /// Set the volume to this value (0–100). The local Spotify app's
    /// N − 1 quirk is the backend's business.
    Absolute(u8),
    /// Sonos: `SnapshotGroupVolume` first if `snapshot`, then
    /// `SetRelativeGroupVolume(delta)`. Report `NewVolume` to
    /// [`VolumeMachine::write_ok`].
    Relative { snapshot: bool, delta: i32 },
}

/// What the caller must do, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Show the volume OSD with this value.
    ShowVolume(u8),
    /// A press with no volume known yet: the OSD waits for the read (SPEC §4),
    /// so it shows nothing or a placeholder. The value follows as
    /// [`Effect::ShowVolume`] when the read returns.
    ShowWaiting,
    /// Show the error OSD for the failure just reported.
    ShowError,
    /// Read the volume, through the command queue. Report the result with
    /// [`VolumeMachine::read_ok`] or [`VolumeMachine::read_failed`].
    Read,
    /// Write the volume, through the command queue. Report the result with
    /// [`VolumeMachine::write_ok`] or [`VolumeMachine::write_failed`].
    Write(VolumeWrite),
    /// Call [`VolumeMachine::tick`] at this instant. Replaces the previous
    /// timer. The same instant is always available from
    /// [`VolumeMachine::deadline`], for a loop that waits on it instead.
    ArmTimer(Instant),
}

/// One unsent press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    /// Volume ±: `+step` or `−step`.
    By(i32),
    /// The menu's slider: this value.
    To(u8),
}

#[derive(Debug, Clone, Copy)]
struct Known {
    value: u8,
    at: Instant,
}

/// The volume ± state of one target. See the module docs.
#[derive(Debug, Clone)]
pub struct VolumeMachine {
    mode: VolumeMode,
    /// `known_volume` and when it was learned (read, poll or write).
    known: Option<Known>,
    /// Absolute mode: the last successful write is authoritative until then.
    authority_until: Option<Instant>,
    /// Unsent presses, in order. The sum of Volume ± presses is the spec's
    /// `pending_delta`.
    presses: Vec<Press>,
    first_unsent_at: Option<Instant>,
    last_press_at: Option<Instant>,
    reading: bool,
    /// The volume the write in flight should give.
    writing: Option<u8>,
    /// Relative mode: the next send must snapshot first.
    snapshot_due: bool,
    /// Last value on the OSD during the current burst, to correct it only
    /// when it changes.
    shown: Option<u8>,
    /// Last deadline announced with [`Effect::ArmTimer`].
    armed: Option<Instant>,
}

impl VolumeMachine {
    pub fn new(mode: VolumeMode) -> Self {
        Self {
            mode,
            known: None,
            authority_until: None,
            presses: Vec::new(),
            first_unsent_at: None,
            last_press_at: None,
            reading: false,
            writing: None,
            snapshot_due: true,
            shown: None,
            armed: None,
        }
    }

    pub fn mode(&self) -> VolumeMode {
        self.mode
    }

    /// The last known volume, e.g. for the tray menu.
    pub fn known_volume(&self) -> Option<u8> {
        self.known.map(|k| k.value)
    }

    /// Nothing pending and nothing in flight: the caller may switch targets.
    pub fn is_idle(&self) -> bool {
        self.presses.is_empty() && !self.reading && self.writing.is_none()
    }

    /// When [`tick`](Self::tick) must be called, if a send is waiting on time
    /// alone. `None` while nothing is pending or a call is in flight (its
    /// result moves things on).
    pub fn deadline(&self) -> Option<Instant> {
        if self.blocked() {
            return None;
        }
        self.send_at()
    }

    /// A Volume + or Volume − press: `delta` is `+step` or `−step`.
    pub fn press(&mut self, now: Instant, delta: i32) -> Vec<Effect> {
        self.push(now, Press::By(delta))
    }

    /// The menu's slider moved to `value` (0–100): like a press, to a value.
    pub fn press_to(&mut self, now: Instant, value: u8) -> Vec<Effect> {
        self.push(now, Press::To(value.min(100)))
    }

    /// The volume is `volume` now, as Tinydial set it outside the presses
    /// (mute, SPEC §4 *Couper le son*), or as presses should start from it
    /// (the volume before a mute). Known and fresh, and in absolute mode
    /// authoritative as after a write. Ignored unless idle: the machine's own
    /// calls in flight are more accurate.
    pub fn assume(&mut self, now: Instant, volume: u8) {
        if !self.is_idle() {
            return;
        }
        self.known = Some(Known { value: volume.min(100), at: now });
        self.authority_until = match self.mode {
            VolumeMode::Absolute => Some(now + AUTHORITY_WINDOW),
            VolumeMode::Relative => None,
        };
    }

    /// The next send snapshots again, as at the start of a burst: after a
    /// Sonos group was muted, so that it is unmuted first (`executor.rs`).
    pub fn restart_burst(&mut self) {
        self.snapshot_due = true;
    }

    fn push(&mut self, now: Instant, press: Press) -> Vec<Effect> {
        let new_burst = self
            .last_press_at
            .is_none_or(|t| now.saturating_duration_since(t) > BURST_GAP);
        if new_burst {
            self.snapshot_due = true;
        }
        self.last_press_at = Some(now);
        if self.presses.is_empty() {
            self.first_unsent_at = Some(now);
        }
        self.presses.push(press);

        let mut fx = Vec::new();
        match self.base() {
            Some(base) => {
                let value = walk(base, &self.presses);
                self.shown = Some(value);
                fx.push(Effect::ShowVolume(value));
            }
            None => fx.push(Effect::ShowWaiting),
        }
        if !self.reading && !self.is_fresh(now) {
            self.reading = true;
            fx.push(Effect::Read);
        }
        self.finish(now, fx)
    }

    /// The timer armed by [`Effect::ArmTimer`] fired. Safe to call at any
    /// time: an early or stale tick does nothing but re-arm.
    pub fn tick(&mut self, now: Instant) -> Vec<Effect> {
        // The caller's timer is spent: announce the deadline again if needed.
        self.armed = None;
        self.finish(now, Vec::new())
    }

    /// The read started by [`Effect::Read`] returned this volume. Replaces the
    /// known volume and corrects the OSD. A result nobody asked for is
    /// ignored (feed polls to [`poll`](Self::poll)).
    pub fn read_ok(&mut self, now: Instant, volume: u8) -> Vec<Effect> {
        if !self.reading {
            return Vec::new();
        }
        self.reading = false;
        self.known = Some(Known { value: volume.min(100), at: now });
        let mut fx = Vec::new();
        self.correct_osd(&mut fx);
        self.finish(now, fx)
    }

    /// The read started by [`Effect::Read`] failed.
    pub fn read_failed(&mut self, now: Instant) -> Vec<Effect> {
        if !self.reading {
            return Vec::new();
        }
        self.fail(now)
    }

    /// The write from [`Effect::Write`] succeeded. `new_volume` is Sonos'
    /// `NewVolume`; pass `None` when the backend returns nothing (absolute
    /// writes): the value sent is then taken as the volume.
    pub fn write_ok(&mut self, now: Instant, new_volume: Option<u8>) -> Vec<Effect> {
        let Some(sent) = self.writing.take() else {
            return Vec::new();
        };
        let value = new_volume.map_or(sent, |v| v.min(100));
        self.known = Some(Known { value, at: now });
        self.authority_until = match self.mode {
            VolumeMode::Absolute => Some(now + AUTHORITY_WINDOW),
            VolumeMode::Relative => None,
        };
        let mut fx = Vec::new();
        self.correct_osd(&mut fx);
        self.finish(now, fx)
    }

    /// The write from [`Effect::Write`] failed.
    pub fn write_failed(&mut self, now: Instant) -> Vec<Effect> {
        if self.writing.is_none() {
            return Vec::new();
        }
        self.fail(now)
    }

    /// A volume seen by the periodic state refresh (SPEC §6). Ignored during
    /// a burst (our own read or write is more accurate) and, in absolute mode,
    /// during the authority window after a write. Returns whether it was
    /// taken.
    pub fn poll(&mut self, now: Instant, volume: u8) -> bool {
        let authoritative = self.authority_until.is_some_and(|t| now < t);
        if !self.is_idle() || authoritative {
            return false;
        }
        self.known = Some(Known { value: volume.min(100), at: now });
        true
    }

    /// Spec §4, *En cas d'échec*: error OSD, then `known_volume` invalidated.
    fn fail(&mut self, now: Instant) -> Vec<Effect> {
        self.known = None;
        self.authority_until = None;
        self.presses.clear();
        self.first_unsent_at = None;
        self.reading = false;
        self.writing = None;
        self.snapshot_due = true;
        self.shown = None;
        self.finish(now, vec![Effect::ShowError])
    }

    /// The volume new presses build on: the value a write in flight should
    /// give, else the known volume.
    fn base(&self) -> Option<u8> {
        self.writing.or(self.known_volume())
    }

    fn is_fresh(&self, now: Instant) -> bool {
        if self.writing.is_some() {
            return true;
        }
        let authoritative = self.authority_until.is_some_and(|t| now < t);
        self.known
            .is_some_and(|k| authoritative || now.saturating_duration_since(k.at) <= STALE_AFTER)
    }

    fn blocked(&self) -> bool {
        self.reading || self.writing.is_some() || self.known.is_none()
    }

    /// When the pending presses are due: debounce, capped by the ceiling.
    fn send_at(&self) -> Option<Instant> {
        if self.presses.is_empty() {
            return None;
        }
        let debounce = self.last_press_at? + DEBOUNCE;
        let ceiling = self.first_unsent_at? + CEILING;
        Some(debounce.min(ceiling))
    }

    /// After a read or write result: show the corrected value if it differs
    /// from what the OSD shows (or if the OSD is still waiting).
    fn correct_osd(&mut self, fx: &mut Vec<Effect>) {
        if self.presses.is_empty() && self.shown.is_none() {
            return;
        }
        if let Some(base) = self.base() {
            let value = walk(base, &self.presses);
            if self.shown != Some(value) {
                self.shown = Some(value);
                fx.push(Effect::ShowVolume(value));
            }
        }
    }

    fn send_if_due(&mut self, now: Instant, fx: &mut Vec<Effect>) {
        if self.reading || self.writing.is_some() {
            return;
        }
        let (Some(known), Some(due)) = (self.known, self.send_at()) else {
            return;
        };
        if now < due {
            return;
        }
        let target = walk(known.value, &self.presses);
        self.presses.clear();
        self.first_unsent_at = None;
        if target == known.value {
            // Already at the bound: nothing to send, the OSD was shown anyway.
            return;
        }
        let write = match self.mode {
            VolumeMode::Absolute => VolumeWrite::Absolute(target),
            VolumeMode::Relative => VolumeWrite::Relative {
                snapshot: std::mem::take(&mut self.snapshot_due),
                delta: i32::from(target) - i32::from(known.value),
            },
        };
        self.writing = Some(target);
        fx.push(Effect::Write(write));
    }

    /// Common tail of every input: send if due, end the burst if idle, and
    /// announce a new deadline.
    fn finish(&mut self, now: Instant, mut fx: Vec<Effect>) -> Vec<Effect> {
        self.send_if_due(now, &mut fx);
        if self.is_idle() {
            self.shown = None;
        }
        let deadline = self.deadline();
        if let Some(at) = deadline {
            if self.armed != Some(at) {
                fx.push(Effect::ArmTimer(at));
            }
        }
        self.armed = deadline;
        fx
    }
}

/// Applies the presses one by one, each clamped to 0–100.
fn walk(base: u8, presses: &[Press]) -> u8 {
    let end = presses.iter().fold(i32::from(base.min(100)), |v, press| match press {
        Press::By(delta) => v.saturating_add(*delta).clamp(0, 100),
        Press::To(value) => i32::from((*value).min(100)),
    });
    end as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use Effect::*;

    const STEP: i32 = 5;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A machine whose volume is known (read) at `t0`.
    fn known_at(mode: VolumeMode, t0: Instant, volume: u8) -> VolumeMachine {
        let mut m = VolumeMachine::new(mode);
        assert!(m.poll(t0, volume));
        m
    }

    fn writes(fx: &[Effect]) -> Vec<VolumeWrite> {
        fx.iter()
            .filter_map(|e| match e {
                Write(w) => Some(*w),
                _ => None,
            })
            .collect()
    }

    // ---- Single press, debounce, ceiling ----

    #[test]
    fn single_press_shows_at_once_and_sends_after_the_debounce() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);

        let fx = m.press(t0 + ms(500), STEP);
        assert_eq!(fx, [ShowVolume(45), ArmTimer(t0 + ms(650))]);
        assert_eq!(m.tick(t0 + ms(649)), [ArmTimer(t0 + ms(650))], "early tick re-arms");
        assert_eq!(m.tick(t0 + ms(650)), [Write(VolumeWrite::Absolute(45))]);
        assert!(!m.is_idle());
        assert_eq!(m.write_ok(t0 + ms(700), None), []);
        assert!(m.is_idle());
        assert_eq!(m.known_volume(), Some(45));
        assert_eq!(m.deadline(), None);
    }

    #[test]
    fn burst_within_150_ms_is_sent_once() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);

        assert_eq!(m.press(t0, STEP), [ShowVolume(45), ArmTimer(t0 + ms(150))]);
        assert_eq!(m.press(t0 + ms(60), STEP), [ShowVolume(50), ArmTimer(t0 + ms(210))]);
        // The third press would push the debounce to 270: the ceiling (300)
        // is still later, so the debounce wins.
        assert_eq!(m.press(t0 + ms(120), -STEP), [ShowVolume(45), ArmTimer(t0 + ms(270))]);
        assert_eq!(m.tick(t0 + ms(270)), [Write(VolumeWrite::Absolute(45))]);
        assert_eq!(m.write_ok(t0 + ms(300), None), []);
        assert_eq!(m.known_volume(), Some(45));
    }

    #[test]
    fn ceiling_caps_the_debounce() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 10);
        m.press(t0, STEP);
        m.press(t0 + ms(100), STEP);
        m.press(t0 + ms(200), STEP);
        // Debounce would be 350; the ceiling is 300 after the first press.
        assert_eq!(m.deadline(), Some(t0 + ms(300)));
        assert_eq!(m.tick(t0 + ms(300)), [Write(VolumeWrite::Absolute(25))]);
    }

    /// Discrete-event simulation of a held key: one `Pressed`, then the
    /// software repeat (500 ms delay, 87 ms interval) until `release`, with
    /// the backend answering each call after `latency`.
    struct Sim {
        t0: Instant,
        m: VolumeMachine,
        timer: Option<Instant>,
        io: Option<(Instant, Effect)>,
        latency: Duration,
        /// Current device volume.
        device: u8,
        /// (time since t0, write)
        sent: Vec<(Duration, VolumeWrite)>,
        shown: Vec<u8>,
    }

    impl Sim {
        fn new(mode: VolumeMode, device: u8, latency: Duration) -> Self {
            let t0 = Instant::now();
            let mut m = VolumeMachine::new(mode);
            assert!(m.poll(t0, device));
            Self { t0, m, timer: None, io: None, latency, device, sent: Vec::new(), shown: Vec::new() }
        }

        fn apply(&mut self, now: Instant, fx: Vec<Effect>) {
            for e in fx {
                match e {
                    ShowVolume(v) => self.shown.push(v),
                    ShowWaiting | ShowError => {}
                    ArmTimer(at) => self.timer = Some(at),
                    Read | Write(_) => {
                        assert!(self.io.is_none(), "two calls in flight");
                        if let Write(w) = e {
                            self.sent.push((now - self.t0, w));
                        }
                        self.io = Some((now + self.latency, e));
                    }
                }
            }
        }

        /// Runs timers and I/O completions up to `until`.
        fn run_until(&mut self, until: Instant) {
            loop {
                let next_io = self.io.map(|(at, _)| at);
                let next = match (self.timer, next_io) {
                    (Some(a), Some(b)) => a.min(b),
                    (a, b) => match a.or(b) {
                        Some(t) => t,
                        None => return,
                    },
                };
                if next > until {
                    return;
                }
                if next_io == Some(next) {
                    let (_, call) = self.io.take().unwrap();
                    let fx = match call {
                        Read => self.m.read_ok(next, self.device),
                        Write(VolumeWrite::Absolute(v)) => {
                            self.device = v;
                            self.m.write_ok(next, None)
                        }
                        Write(VolumeWrite::Relative { delta, .. }) => {
                            self.device = (i32::from(self.device) + delta).clamp(0, 100) as u8;
                            self.m.write_ok(next, Some(self.device))
                        }
                        _ => unreachable!(),
                    };
                    self.apply(next, fx);
                } else {
                    self.timer = None;
                    let fx = self.m.tick(next);
                    self.apply(next, fx);
                }
            }
        }

        fn press(&mut self, at: Instant, delta: i32) {
            self.run_until(at);
            let fx = self.m.press(at, delta);
            self.apply(at, fx);
        }

        /// Holds the key from `start` to `release` (times since t0).
        fn hold(&mut self, start: Duration, release: Duration, delta: i32) -> usize {
            let mut presses = 0;
            let mut t = start;
            while t < release {
                self.press(self.t0 + t, delta);
                presses += 1;
                t += if t == start { ms(500) } else { ms(87) };
            }
            presses
        }
    }

    #[test]
    fn held_key_sends_every_300_ms() {
        let mut sim = Sim::new(VolumeMode::Absolute, 10, ms(40));
        let presses = sim.hold(ms(1000), ms(3000), 1);
        sim.run_until(sim.t0 + ms(5000));

        // One press at 1000, repeats from 1500 every 87 ms up to 2979.
        assert_eq!(presses, 1 + 18);
        let times: Vec<u64> = sim.sent.iter().map(|(t, _)| t.as_millis() as u64).collect();
        // The single first press goes after the debounce; then the repeats
        // go at the ceiling, 300 ms after the first press not yet sent, so
        // one send every 300 ms plus the wait for the next repeat.
        assert_eq!(times[0], 1150);
        assert_eq!(times[1], 1500 + 300);
        let (last, ceiling_sends) = times[1..].split_last().unwrap();
        assert!(ceiling_sends.len() >= 3, "{times:?}");
        for pair in ceiling_sends.windows(2) {
            let gap = pair[1] - pair[0];
            assert!((300..300 + 87).contains(&gap), "gap {gap} ms in {times:?}");
        }
        // After the release, the last presses go after the debounce of the
        // last one (2979).
        assert_eq!(*last, 2979 + 150);
        // Every press counted, nothing lost, one OSD per press.
        assert_eq!(sim.device, 10 + 19);
        assert_eq!(sim.shown.len(), 19);
        assert_eq!(sim.shown.last(), Some(&29));
        assert!(sim.m.is_idle());
    }

    // ---- Reads: stale value, first use ----

    #[test]
    fn stale_volume_is_read_in_parallel_and_the_osd_corrected() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);

        // 3 s later the known volume is stale: OSD at once from it, and a read.
        let t1 = t0 + ms(3000);
        assert_eq!(m.press(t1, STEP), [ShowVolume(45), Read]);
        // No timer while the read is in flight: its result moves things on.
        assert_eq!(m.deadline(), None);
        assert_eq!(m.press(t1 + ms(50), STEP), [ShowVolume(50)], "no second read");
        // The volume was changed elsewhere: the OSD is corrected, and the
        // presses apply to the value read.
        assert_eq!(m.read_ok(t1 + ms(100), 70), [ShowVolume(80), ArmTimer(t1 + ms(200))]);
        assert_eq!(m.tick(t1 + ms(200)), [Write(VolumeWrite::Absolute(80))]);
    }

    #[test]
    fn read_matching_the_osd_does_not_show_it_again() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        let t1 = t0 + ms(2500);
        assert_eq!(m.press(t1, STEP), [ShowVolume(45), Read]);
        assert_eq!(m.read_ok(t1 + ms(30), 40), [ArmTimer(t1 + ms(150))]);
    }

    #[test]
    fn read_late_after_the_deadline_sends_at_once() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        let t1 = t0 + ms(5000);
        m.press(t1, STEP);
        assert_eq!(m.tick(t1 + ms(150)), [], "blocked by the read");
        let fx = m.read_ok(t1 + ms(400), 40);
        assert_eq!(fx, [Write(VolumeWrite::Absolute(45))]);
    }

    #[test]
    fn first_use_waits_for_the_read() {
        let t0 = Instant::now();
        let mut m = VolumeMachine::new(VolumeMode::Absolute);
        assert_eq!(m.deadline(), None);

        assert_eq!(m.press(t0, STEP), [ShowWaiting, Read]);
        assert_eq!(m.press(t0 + ms(80), STEP), [ShowWaiting], "still waiting, one read");
        assert_eq!(m.tick(t0 + ms(230)), [], "nothing to send without a volume");
        // The read returns after the debounce: OSD and send at once.
        assert_eq!(
            m.read_ok(t0 + ms(260), 30),
            [ShowVolume(40), Write(VolumeWrite::Absolute(40))]
        );
        assert_eq!(m.write_ok(t0 + ms(300), None), []);
        assert_eq!(m.known_volume(), Some(40));
    }

    #[test]
    fn first_use_read_before_the_debounce() {
        let t0 = Instant::now();
        let mut m = VolumeMachine::new(VolumeMode::Absolute);
        assert_eq!(m.press(t0, -STEP), [ShowWaiting, Read]);
        assert_eq!(m.read_ok(t0 + ms(20), 30), [ShowVolume(25), ArmTimer(t0 + ms(150))]);
        assert_eq!(m.tick(t0 + ms(150)), [Write(VolumeWrite::Absolute(25))]);
    }

    #[test]
    fn read_result_after_newer_presses_applies_all_of_them() {
        let t0 = Instant::now();
        let mut m = VolumeMachine::new(VolumeMode::Absolute);
        m.press(t0, STEP);
        m.press(t0 + ms(40), STEP);
        m.press(t0 + ms(80), STEP);
        assert_eq!(m.read_ok(t0 + ms(100), 50), [ShowVolume(65), ArmTimer(t0 + ms(230))]);
        assert_eq!(writes(&m.tick(t0 + ms(230))), [VolumeWrite::Absolute(65)]);
    }

    // ---- Writes in flight ----

    #[test]
    fn presses_during_a_write_build_on_the_value_sent() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        m.press(t0, STEP);
        assert_eq!(writes(&m.tick(t0 + ms(150))), [VolumeWrite::Absolute(45)]);

        // The write is slow; presses keep showing at once, without a read.
        assert_eq!(m.press(t0 + ms(200), STEP), [ShowVolume(50)]);
        assert_eq!(m.press(t0 + ms(287), STEP), [ShowVolume(55)]);
        assert_eq!(m.deadline(), None, "no second write while one is in flight");
        // The write returns after the next send came due (287 + 150): it leaves at once.
        assert_eq!(m.write_ok(t0 + ms(600), None), [Write(VolumeWrite::Absolute(55))]);
        assert_eq!(m.write_ok(t0 + ms(650), None), []);
        assert_eq!(m.known_volume(), Some(55));
    }

    #[test]
    fn write_returning_before_the_next_deadline_arms_the_timer() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        m.press(t0, STEP);
        m.tick(t0 + ms(150));
        assert_eq!(m.press(t0 + ms(160), STEP), [ShowVolume(50)]);
        assert_eq!(m.write_ok(t0 + ms(190), None), [ArmTimer(t0 + ms(310))]);
        assert_eq!(writes(&m.tick(t0 + ms(310))), [VolumeWrite::Absolute(50)]);
    }

    // ---- Bounds ----

    #[test]
    fn already_at_100_shows_the_osd_but_sends_nothing() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 100);
        assert_eq!(m.press(t0, STEP), [ShowVolume(100), ArmTimer(t0 + ms(150))]);
        assert_eq!(m.press(t0 + ms(50), STEP), [ShowVolume(100), ArmTimer(t0 + ms(200))]);
        assert_eq!(m.tick(t0 + ms(200)), []);
        assert!(m.is_idle());
    }

    #[test]
    fn already_at_0_sends_nothing() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Relative, t0, 0);
        assert_eq!(m.press(t0, -STEP), [ShowVolume(0), ArmTimer(t0 + ms(150))]);
        assert_eq!(m.tick(t0 + ms(150)), []);
    }

    #[test]
    fn sends_are_clamped_to_0_and_100() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 97);
        assert_eq!(m.press(t0, STEP)[0], ShowVolume(100));
        assert_eq!(writes(&m.tick(t0 + ms(150))), [VolumeWrite::Absolute(100)]);

        let mut m = known_at(VolumeMode::Absolute, t0, 3);
        assert_eq!(m.press(t0, -STEP)[0], ShowVolume(0));
        assert_eq!(writes(&m.tick(t0 + ms(150))), [VolumeWrite::Absolute(0)]);
    }

    #[test]
    fn presses_are_clamped_one_by_one() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 98);
        assert_eq!(m.press(t0, STEP)[0], ShowVolume(100));
        assert_eq!(m.press(t0 + ms(30), STEP)[0], ShowVolume(100));
        // The sum would stay at clamp(98 + 5) = 100: the press down would be lost.
        assert_eq!(m.press(t0 + ms(60), -STEP)[0], ShowVolume(95));
        assert_eq!(writes(&m.tick(t0 + ms(210))), [VolumeWrite::Absolute(95)]);
    }

    #[test]
    fn back_to_the_known_value_sends_nothing() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 50);
        m.press(t0, STEP);
        m.press(t0 + ms(40), -STEP);
        assert_eq!(m.tick(t0 + ms(190)), []);
        assert!(m.is_idle());
    }

    // ---- Authority window and polls ----

    #[test]
    fn written_value_beats_polls_for_3_s() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        m.press(t0, STEP);
        m.tick(t0 + ms(150));
        let written = t0 + ms(200);
        m.write_ok(written, None);

        // Spotify Connect propagates late: the poll still sees the old value.
        assert!(!m.poll(written + ms(1000), 40));
        assert_eq!(m.known_volume(), Some(45));
        // Within the window the written value is fresh: no read on a press.
        assert_eq!(m.press(written + ms(2500), STEP), [ShowVolume(50), ArmTimer(written + ms(2650))]);
        m.tick(written + ms(2650));
        m.write_ok(written + ms(2700), None);

        // After the window, polls are taken again.
        let later = written + ms(2700) + AUTHORITY_WINDOW;
        assert!(m.poll(later, 30));
        assert_eq!(m.known_volume(), Some(30));
    }

    #[test]
    fn stale_after_the_window_reads_again() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        m.press(t0, STEP);
        m.tick(t0 + ms(150));
        m.write_ok(t0 + ms(200), None);
        assert_eq!(m.press(t0 + ms(3300), STEP), [ShowVolume(50), Read]);
    }

    #[test]
    fn sonos_has_no_authority_window() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Relative, t0, 40);
        m.press(t0, STEP);
        m.tick(t0 + ms(150));
        m.write_ok(t0 + ms(170), Some(45));
        assert!(m.poll(t0 + ms(500), 38));
        assert_eq!(m.known_volume(), Some(38));
    }

    #[test]
    fn polls_are_ignored_during_a_burst() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Relative, t0, 40);
        m.press(t0, STEP);
        assert!(!m.poll(t0 + ms(10), 20), "presses pending");
        m.tick(t0 + ms(150));
        assert!(!m.poll(t0 + ms(160), 20), "write in flight");
        m.write_ok(t0 + ms(170), Some(45));
        assert!(m.poll(t0 + ms(180), 44));
    }

    // ---- Sonos (relative mode) ----

    #[test]
    fn sonos_snapshots_only_on_the_first_send_of_a_burst() {
        let mut sim = Sim::new(VolumeMode::Relative, 20, ms(25));
        let presses = sim.hold(ms(1000), ms(2500), STEP);
        sim.run_until(sim.t0 + ms(3000));

        let sent: Vec<VolumeWrite> = sim.sent.iter().map(|(_, w)| *w).collect();
        assert!(sent.len() >= 3, "{sent:?}");
        assert_eq!(sent[0], VolumeWrite::Relative { snapshot: true, delta: STEP });
        for w in &sent[1..] {
            assert!(matches!(w, VolumeWrite::Relative { snapshot: false, .. }), "{sent:?}");
        }
        let total: i32 = sent
            .iter()
            .map(|w| match w {
                VolumeWrite::Relative { delta, .. } => *delta,
                VolumeWrite::Absolute(_) => unreachable!(),
            })
            .sum();
        assert_eq!(total, presses as i32 * STEP);
        assert_eq!(i32::from(sim.device), 20 + total);

        // A new burst after a pause snapshots again.
        let before = sim.sent.len();
        sim.press(sim.t0 + ms(6000), -STEP);
        sim.run_until(sim.t0 + ms(7000));
        assert_eq!(sim.sent[before].1, VolumeWrite::Relative { snapshot: true, delta: -STEP });
    }

    #[test]
    fn sonos_new_volume_becomes_the_known_volume() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Relative, t0, 40);
        assert_eq!(m.press(t0, STEP), [ShowVolume(45), ArmTimer(t0 + ms(150))]);
        assert_eq!(
            m.tick(t0 + ms(150)),
            [Write(VolumeWrite::Relative { snapshot: true, delta: 5 })]
        );
        // Someone else had changed the volume: Sonos answers 52, the OSD follows.
        assert_eq!(m.write_ok(t0 + ms(175), Some(52)), [ShowVolume(52)]);
        assert_eq!(m.known_volume(), Some(52));
        // Same burst: no new snapshot, and the delta builds on 52.
        assert_eq!(m.press(t0 + ms(400), STEP), [ShowVolume(57), ArmTimer(t0 + ms(550))]);
        assert_eq!(
            m.tick(t0 + ms(550)),
            [Write(VolumeWrite::Relative { snapshot: false, delta: 5 })]
        );
    }

    #[test]
    fn sonos_delta_is_clamped_at_the_bounds() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Relative, t0, 98);
        m.press(t0, STEP);
        m.press(t0 + ms(50), STEP);
        assert_eq!(
            m.tick(t0 + ms(200)),
            [Write(VolumeWrite::Relative { snapshot: true, delta: 2 })]
        );
    }

    #[test]
    fn sonos_snapshot_waits_for_a_real_send() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Relative, t0, 100);
        m.press(t0, STEP);
        assert_eq!(m.tick(t0 + ms(150)), [], "nothing sent at 100");
        m.press(t0 + ms(400), -STEP);
        assert_eq!(
            m.tick(t0 + ms(550)),
            [Write(VolumeWrite::Relative { snapshot: true, delta: -5 })]
        );
    }

    // ---- Failures ----

    #[test]
    fn write_failure_shows_an_error_and_invalidates_the_volume() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        m.press(t0, STEP);
        m.tick(t0 + ms(150));
        m.press(t0 + ms(200), STEP);
        assert_eq!(m.write_failed(t0 + ms(250)), [ShowError]);
        assert_eq!(m.known_volume(), None);
        assert!(m.is_idle(), "the presses not yet sent are dropped");
        assert_eq!(m.deadline(), None);
        // The next press starts over: wait for a fresh read.
        assert_eq!(m.press(t0 + ms(400), STEP), [ShowWaiting, Read]);
    }

    #[test]
    fn read_failure_shows_an_error_and_sends_nothing() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        assert_eq!(m.press(t0 + ms(3000), STEP), [ShowVolume(45), Read]);
        assert_eq!(m.read_failed(t0 + ms(3100)), [ShowError]);
        assert_eq!(m.known_volume(), None);
        assert_eq!(m.tick(t0 + ms(3150)), []);
        assert!(m.is_idle());
    }

    #[test]
    fn sonos_failure_snapshots_again() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Relative, t0, 40);
        m.press(t0, STEP);
        m.tick(t0 + ms(150));
        m.write_failed(t0 + ms(170));
        m.press(t0 + ms(300), STEP);
        m.read_ok(t0 + ms(320), 40);
        assert_eq!(
            writes(&m.tick(t0 + ms(450))),
            [VolumeWrite::Relative { snapshot: true, delta: 5 }]
        );
    }

    #[test]
    fn unexpected_results_are_ignored() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        assert_eq!(m.read_ok(t0, 10), []);
        assert_eq!(m.read_failed(t0), []);
        assert_eq!(m.write_ok(t0, Some(10)), []);
        assert_eq!(m.write_failed(t0), []);
        assert_eq!(m.known_volume(), Some(40));
    }

    // ---- Slider and mute (G1) ----

    #[test]
    fn slider_goes_to_its_value_through_the_debounce() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        assert_eq!(m.press_to(t0, 52), [ShowVolume(52), ArmTimer(t0 + DEBOUNCE)]);
        assert_eq!(m.press_to(t0 + ms(40), 60), [ShowVolume(60), ArmTimer(t0 + ms(40) + DEBOUNCE)]);
        assert_eq!(writes(&m.tick(t0 + ms(190))), [VolumeWrite::Absolute(60)]);

        // Sonos: the slider's value becomes a relative step.
        let mut m = known_at(VolumeMode::Relative, t0, 40);
        m.press_to(t0, 25);
        assert_eq!(writes(&m.tick(t0 + ms(150))), [VolumeWrite::Relative { snapshot: true, delta: -15 }]);
    }

    #[test]
    fn slider_value_holds_against_a_late_read() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 40);
        // Stale: the press reads again; the read brings 70 (changed elsewhere).
        assert_eq!(m.press_to(t0 + ms(3000), 55), [ShowVolume(55), Read]);
        assert_eq!(m.read_ok(t0 + ms(3020), 70), [ArmTimer(t0 + ms(3000) + DEBOUNCE)]);
        assert_eq!(writes(&m.tick(t0 + ms(3150))), [VolumeWrite::Absolute(55)]);
    }

    #[test]
    fn assumed_volume_is_known_and_authoritative() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 45);
        m.assume(t0 + ms(100), 0);
        assert_eq!(m.known_volume(), Some(0));
        assert!(!m.poll(t0 + ms(1000), 45), "a poll right after the mute is older than it");
        // Volume ± from the volume before the mute: 45 + 5.
        m.assume(t0 + ms(5000), 45);
        assert_eq!(m.press(t0 + ms(5000), STEP), [ShowVolume(50), ArmTimer(t0 + ms(5000) + DEBOUNCE)]);
        assert_eq!(writes(&m.tick(t0 + ms(5150))), [VolumeWrite::Absolute(50)]);
    }

    #[test]
    fn assume_waits_for_the_machine_to_be_idle() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Absolute, t0, 45);
        m.press(t0, STEP);
        m.assume(t0 + ms(10), 0);
        assert_eq!(writes(&m.tick(t0 + ms(150))), [VolumeWrite::Absolute(50)], "the press keeps its base");
    }

    #[test]
    fn restart_burst_snapshots_again() {
        let t0 = Instant::now();
        let mut m = known_at(VolumeMode::Relative, t0, 40);
        m.press(t0, STEP);
        m.tick(t0 + ms(150));
        m.write_ok(t0 + ms(170), Some(45));
        // Muted in the middle of the burst: the next send unmutes first.
        m.restart_burst();
        m.press(t0 + ms(500), STEP);
        assert_eq!(writes(&m.tick(t0 + ms(650))), [VolumeWrite::Relative { snapshot: true, delta: 5 }]);
    }

    #[test]
    fn walk_clamps_each_step() {
        use Press::*;
        assert_eq!(walk(50, &[]), 50);
        assert_eq!(walk(50, &[By(5), By(5)]), 60);
        assert_eq!(walk(2, &[By(-5), By(5)]), 5);
        assert_eq!(walk(100, &[By(50), By(-10)]), 90);
        assert_eq!(walk(0, &[By(i32::MIN), By(i32::MAX)]), 100);
        assert_eq!(walk(40, &[By(5), To(20), By(5)]), 25);
        assert_eq!(walk(40, &[To(200)]), 100);
    }
}
