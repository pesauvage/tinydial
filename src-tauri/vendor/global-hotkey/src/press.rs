// Tinydial: tells a new press of a held hot key from a Windows repeat.
//
// Windows hot keys are registered without `MOD_NOREPEAT`, and their release
// is found by reading the key every 50 ms. A key that goes down and up
// between two reads (a rotary knob sends F23 or F24 taps of 8 ms, 16 ms
// apart) still looks held when its next press comes, and that press was
// dropped as a repeat: 2 steps out of 13 on a fast turn.
//
// Windows starts repeating a held key only after the keyboard delay (250 ms
// at the shortest), so a press that comes sooner after the last press
// passed on is a new one: the key went up in between, unseen.
//
// Kept free of any OS call so that it can be tested on its own:
// `rustc --edition 2021 --test src/press.rs`.

use std::time::{Duration, Instant};

/// Below Windows' shortest keyboard delay (250 ms), with a margin for a late
/// `WM_HOTKEY`.
pub const NEW_PRESS_WITHIN: Duration = Duration::from_millis(200);

/// What a `WM_HOTKEY` for a hot key is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// The key was not seen held: a press.
    First,
    /// The key still looks held, but went up and down again since the last
    /// press passed on: a release, then a press.
    Again,
    /// The key is held: a repeat from Windows, dropped.
    Repeat,
}

/// `last_passed`: when the last press of this hot key was passed on, if its
/// release is still awaited.
pub fn classify(last_passed: Option<Instant>, now: Instant) -> Press {
    match last_passed {
        None => Press::First,
        Some(passed) if now.saturating_duration_since(passed) < NEW_PRESS_WITHIN => Press::Again,
        Some(_) => Press::Repeat,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_press_without_a_held_key_is_a_first_press() {
        assert_eq!(classify(None, Instant::now()), Press::First);
    }

    #[test]
    fn knob_taps_are_new_presses() {
        // Taps 16 to 32 ms apart, as measured on the knob.
        let start = Instant::now();
        let mut passed = start;
        for gap in [32, 24, 24, 24, 16, 32, 16, 24, 16, 24, 24, 40] {
            let now = passed + gap * MS;
            assert_eq!(classify(Some(passed), now), Press::Again);
            passed = now;
        }
    }

    #[test]
    fn windows_repeats_of_a_held_key_are_dropped() {
        // First repeat after the keyboard delay, then about every 33 ms; the
        // last press passed on stays the first one.
        let pressed = Instant::now();
        for after in [250, 283, 316, 500, 1000] {
            assert_eq!(classify(Some(pressed), pressed + after * MS), Press::Repeat);
        }
    }
}
