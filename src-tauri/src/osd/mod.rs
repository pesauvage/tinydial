//! Native on-screen display (OSD, SPEC §5): a capsule at the top centre of
//! the screen that holds the mouse, just under the notch (or the menu bar)
//! on macOS; a Fluent bubble at the bottom centre, above the taskbar, on
//! Windows.
//! It never takes focus and lets clicks through. Every bubble has the same
//! width; a line too long scrolls once instead of widening it. It stays
//! for its kind's duration ([`visible_for`]) after the last update, then
//! fades out.
//!
//! [`layout`] decides sizes, positions and the scroll, for every platform.
//! Each platform module exposes `show(&OsdContent, &Style) -> f64` (the
//! seconds its scroll still needs) and `hide(generation)`, which run on the
//! main thread; [`show`] takes care of that.

pub mod layout;
mod shadow;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};
use tracing::warn;

use crate::config::{self, Config, ConfigStore};
use crate::messages::Text;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "macos")]
pub use macos::{remote_appearance, remote_backdrop, remote_menu};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub mod acrylic_spike;
#[cfg(windows)]
use self::windows as platform;
#[cfg(windows)]
pub use self::windows::{remote_appearance, remote_backdrop};
/// The icon font, for the tray menu's icons.
#[cfg(windows)]
pub(crate) use self::windows::{first_font, ICON_FONTS};

/// No bubble on other systems (out of scope, SPEC §1).
#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    pub fn show(_content: &super::OsdContent, _style: &super::Style) -> f64 {
        0.0
    }
    pub fn hide(_generation: u64) {}
}

/// Volume, Play, Pause, start of the track.
pub const SHORT: Duration = Duration::from_millis(1200);
/// A new title, lengthened while it scrolls.
pub const TITLE: Duration = Duration::from_secs(3);
pub const ERROR: Duration = Duration::from_secs(3);
/// The longest a bubble stays, scroll included.
pub const LONGEST: Duration = Duration::from_secs(7);
/// Entry: fade, 4 pt drop and a slight bounce from 96 % scale.
const ENTRY_SECS: f64 = 0.2;
/// Entry with « Reduce motion »: a fade only.
const REDUCED_ENTRY_SECS: f64 = 0.15;
const EXIT_SECS: f64 = 0.25;
/// A safety net for absurd texts: they scroll within 5 s anyway.
const MAX_LINE_CHARS: usize = 200;
/// Errors wrap on 3 lines at most and are short by design (`messages`).
const MAX_ERROR_CHARS: usize = 120;

/// The artist of the preview of the width and speed settings (A-1); its
/// long title (`Text::PreviewTitle`) scrolls even in the widest bubble.
pub const PREVIEW_ARTIST: &str = "Wolfgang Amadeus Mozart";

/// Glyph drawn before a message (vector symbols, never emoji).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdIcon {
    Play,
    Pause,
    Next,
    Previous,
    /// « Son coupé » (G1).
    Muted,
    /// « Aléatoire : oui / non » (G1).
    Shuffle,
    /// « Répétition : oui / non » (G1).
    Repeat,
    /// The result of a check for updates asked from the menu (G3; macOS
    /// until milestone C).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Update,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OsdContent {
    /// Volume bar with its percentage (0–100). `player` is the tray's name
    /// of the target (« Arc Ultra + One (Sonos) »), shown above the bar if
    /// the option is on.
    Volume { percent: u8, player: String },
    /// An icon and one line: « Lecture », « Pause », « Suivant »…
    Message { icon: OsdIcon, text: String },
    /// A new title on its first line, the artist on the second.
    Track { icon: OsdIcon, title: String, artist: Option<String> },
    /// A warning icon and a short message, wrapped on up to three lines.
    Error(String),
}

impl OsdContent {
    /// Clamps the volume and cuts absurdly long texts.
    fn fitted(self) -> Self {
        let line = |text: String| truncate(&text, MAX_LINE_CHARS);
        match self {
            OsdContent::Volume { percent, player } => {
                OsdContent::Volume { percent: percent.min(100), player: line(player) }
            }
            OsdContent::Message { icon, text } => OsdContent::Message { icon, text: line(text) },
            OsdContent::Track { icon, title, artist } => OsdContent::Track {
                icon,
                title: line(title),
                artist: artist.map(line).filter(|artist| !artist.is_empty()),
            },
            OsdContent::Error(text) => OsdContent::Error(truncate(&text, MAX_ERROR_CHARS)),
        }
    }

    /// How long the bubble stays without its scroll.
    fn base_duration(&self) -> Duration {
        match self {
            OsdContent::Volume { .. } | OsdContent::Message { .. } => SHORT,
            OsdContent::Track { .. } => TITLE,
            OsdContent::Error(_) => ERROR,
        }
    }
}

/// The bubble's settings (SPEC §7 *Bulle*): from the config, or the values
/// being set in Settings for the preview.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Points on macOS, pixels at 100 % on Windows.
    pub width: f64,
    /// Points per second.
    pub scroll_speed: f64,
    pub show_player: bool,
}

impl Style {
    /// The config's settings.
    pub fn current(app: &AppHandle) -> Self {
        Self::from_config(&current_config(app))
    }

    fn from_config(config: &Config) -> Self {
        Self {
            width: config.osd_width.into(),
            scroll_speed: config.osd_scroll_speed.into(),
            show_player: config.osd_show_player,
        }
    }
}

/// How long a bubble stays once shown: its kind's duration, lengthened to
/// let a scroll end (its last pause included), at most [`LONGEST`].
pub fn visible_for(content: &OsdContent, scroll_secs: f64) -> Duration {
    let scroll = Duration::try_from_secs_f64(scroll_secs).unwrap_or(Duration::ZERO);
    content.base_duration().max(scroll.min(LONGEST))
}

/// Whether [`show`] put the bubble on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Shown {
    Displayed,
    /// The OSD is turned off in the config: errors must be shown elsewhere
    /// (tray badge and menu, SPEC §5 *Quand l'OSD est désactivé*).
    Suppressed,
}

/// Shows (or updates) the bubble, unless the OSD is turned off in the config.
/// Callable from any thread.
pub fn show(app: &AppHandle, content: OsdContent) -> Shown {
    let config = current_config(app);
    if !config.osd_enabled {
        return Shown::Suppressed;
    }
    display(app, content, Style::from_config(&config));
    Shown::Displayed
}

/// Shows the bubble whatever the config says (the `--osd-*` dev tools).
pub fn show_always(app: &AppHandle, content: OsdContent) {
    display(app, content, Style::current(app));
}

/// Shows the bubble with other settings than the config's (`--osd-remote`).
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
pub fn show_with(app: &AppHandle, content: OsdContent, style: Style) {
    display(app, content, style);
}

/// Preview for Settings (SPEC §7, A-1): the real bubble at its place, with
/// a long title that scrolls, at a width and speed not saved yet. Each call
/// replays it from the start. Values out of range are clamped.
pub fn preview(app: &AppHandle, width: u16, scroll_speed: u16) {
    let style = Style {
        width: config::clamp_osd_width(width.into()).into(),
        scroll_speed: config::clamp_osd_scroll_speed(scroll_speed.into()).into(),
        show_player: false,
    };
    let content = OsdContent::Track {
        icon: OsdIcon::Next,
        title: Text::PreviewTitle.get().into(),
        artist: Some(PREVIEW_ARTIST.into()),
    };
    display(app, content, style);
}

fn current_config(app: &AppHandle) -> Config {
    app.try_state::<ConfigStore>().map(|store| store.get()).unwrap_or_default()
}

fn display(app: &AppHandle, content: OsdContent, style: Style) {
    let content = content.fitted();
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let timer = hide_timer(app);
    // The duration depends on the scroll, measured by the platform.
    let shown = app.run_on_main_thread(move || {
        let scroll = platform::show(&content, &style);
        if is_current(generation) {
            timer.schedule(generation, Instant::now() + visible_for(&content, scroll));
        }
    });
    if let Err(e) = shown {
        warn!("cannot show the OSD: {e}");
    }
}

/// Bumped on every show: a hide only applies to the latest show, and a
/// fade-out interrupted by a show does not end by hiding the bubble.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn is_current(generation: u64) -> bool {
    GENERATION.load(Ordering::SeqCst) == generation
}

/// One thread for the whole app hides the bubble when it is due; each show
/// pushes the deadline back.
struct HideTimer {
    due: Mutex<Option<(u64, Instant)>>,
    wake: Condvar,
}

static HIDE_TIMER: OnceLock<Arc<HideTimer>> = OnceLock::new();

fn hide_timer(app: &AppHandle) -> &'static HideTimer {
    HIDE_TIMER.get_or_init(|| {
        let timer = Arc::new(HideTimer {
            due: Mutex::new(None),
            wake: Condvar::new(),
        });
        let thread_timer = Arc::clone(&timer);
        let app = app.clone();
        let spawned = std::thread::Builder::new()
            .name("osd-hide".into())
            .spawn(move || thread_timer.run(&app));
        if let Err(e) = spawned {
            warn!("cannot start the OSD timer, bubbles will stay on screen: {e}");
        }
        timer
    })
}

impl HideTimer {
    fn schedule(&self, generation: u64, at: Instant) {
        *self.lock() = Some((generation, at));
        self.wake.notify_one();
    }

    fn run(&self, app: &AppHandle) {
        let mut due = self.lock();
        loop {
            let Some((generation, at)) = *due else {
                due = self.wake.wait(due).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let now = Instant::now();
            if now < at {
                due = self
                    .wake
                    .wait_timeout(due, at - now)
                    .map(|(guard, _)| guard)
                    .unwrap_or_else(|poisoned| poisoned.into_inner().0);
                continue;
            }
            *due = None;
            drop(due);
            // Checked again on the main thread, where shows are applied.
            let hide = move || {
                if is_current(generation) {
                    platform::hide(generation);
                }
            };
            if let Err(e) = app.run_on_main_thread(hide) {
                warn!("cannot hide the OSD: {e}");
            }
            due = self.lock();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<(u64, Instant)>> {
        self.due.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Cuts `text` to at most `max` characters, ending with « … » when cut.
/// Works on characters, never inside one, and drops the spaces and joiners
/// left before the ellipsis.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    // A zero-width joiner or a variation selector would glue the ellipsis to
    // half an emoji.
    let mut cut = kept
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '\u{200D}' | '\u{FE0E}' | '\u{FE0F}'))
        .to_owned();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{Lang, BUBBLE_ERRORS};

    #[test]
    fn keeps_short_text() {
        assert_eq!(truncate("Gaffed Card", 40), "Gaffed Card");
        assert_eq!(truncate("", 40), "");
        let exactly_40 = "a".repeat(40);
        assert_eq!(truncate(&exactly_40, 40), exactly_40);
    }

    #[test]
    fn cuts_long_text_with_an_ellipsis() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        let title = "Un titre extrêmement long qui doit être tronqué proprement dans la bulle";
        let cut = truncate(title, 40);
        assert_eq!(cut, "Un titre extrêmement long qui doit être…");
        assert_eq!(cut.chars().count(), 40);
    }

    #[test]
    fn counts_characters_not_bytes() {
        // Multi-byte characters: no panic, no broken character.
        assert_eq!(truncate("ééééé", 4), "ééé…");
        assert_eq!(truncate("日本語のタイトル", 5), "日本語の…");
        assert_eq!(truncate("🎵🎵🎵🎵🎵", 3), "🎵🎵…");
    }

    #[test]
    fn no_space_or_joiner_before_the_ellipsis() {
        assert_eq!(truncate("abc   defgh", 6), "abc…");
        // Family emoji: man, ZWJ, woman, ZWJ, girl.
        assert_eq!(truncate("ab👨\u{200D}👩\u{200D}👧", 5), "ab👨…");
        assert_eq!(truncate("ab❤\u{FE0F}cdef", 5), "ab❤…");
    }

    #[test]
    fn trims_surrounding_spaces() {
        assert_eq!(truncate("  Pause \n", 40), "Pause");
    }

    #[test]
    fn content_is_fitted_before_display() {
        let volume = OsdContent::Volume { percent: 130, player: "Spotify".into() }.fitted();
        assert_eq!(volume, OsdContent::Volume { percent: 100, player: "Spotify".into() });
        let long = "x".repeat(500);
        let OsdContent::Track { title, artist, .. } =
            OsdContent::Track { icon: OsdIcon::Next, title: long.clone(), artist: Some(" ".into()) }.fitted()
        else {
            unreachable!()
        };
        assert_eq!(title.chars().count(), MAX_LINE_CHARS);
        assert_eq!(artist, None, "a blank artist is no artist");
        let OsdContent::Error(text) = OsdContent::Error(long).fitted() else { unreachable!() };
        assert_eq!(text.chars().count(), MAX_ERROR_CHARS);
    }

    #[test]
    fn durations_per_kind() {
        let volume = OsdContent::Volume { percent: 40, player: "Spotify".into() };
        let pause = OsdContent::Message { icon: OsdIcon::Pause, text: "Pause".into() };
        let title = OsdContent::Track { icon: OsdIcon::Next, title: "A".into(), artist: None };
        let error = OsdContent::Error(Text::NoPlayer.get().into());
        assert_eq!(visible_for(&volume, 0.0), Duration::from_millis(1200));
        assert_eq!(visible_for(&pause, 0.0), Duration::from_millis(1200));
        assert_eq!(visible_for(&title, 0.0), Duration::from_secs(3));
        assert_eq!(visible_for(&error, 0.0), Duration::from_secs(3));
        // Lengthened while a line scrolls, never past 7 s.
        assert_eq!(visible_for(&title, 2.5), Duration::from_secs(3));
        assert_eq!(visible_for(&title, 5.5), Duration::from_millis(5500));
        assert_eq!(visible_for(&title, 9.0), Duration::from_secs(7));
        assert_eq!(visible_for(&volume, 4.0), Duration::from_secs(4), "a long player name");
        assert_eq!(visible_for(&volume, f64::NAN), Duration::from_millis(1200));
    }

    #[test]
    fn style_comes_from_the_config() {
        let config = Config { osd_width: 340, osd_scroll_speed: 50, osd_show_player: true, ..Config::default() };
        assert_eq!(Style::from_config(&config), Style { width: 340.0, scroll_speed: 50.0, show_player: true });
    }

    /// Cheap guard on every platform: a message of 2 lines at 280 pt holds
    /// about 60 characters of SF Pro 13 (the real check is
    /// `macos::tests::messages_fit_the_bubble`), in both languages.
    #[test]
    fn bubble_messages_are_short() {
        for lang in Lang::ALL {
            for message in BUBBLE_ERRORS.map(|text| text.in_lang(lang)) {
                let chars = message.chars().count();
                assert!(chars <= 64, "« {message} »: {chars} characters, keep bubble messages short (SPEC §5)");
            }
        }
    }
}
