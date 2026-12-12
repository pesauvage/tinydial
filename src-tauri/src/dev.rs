//! Developer tools (see CLAUDE.md):
//! - `tinydial --osd-demo`: every kind of bubble in turn, each for its duration;
//! - `tinydial --osd-ramp`: Volume + held from 0 % at the keyboard repeat rate,
//!   to film the bar;
//! - `tinydial --osd-preview [WIDTH SPEED]`: the preview of the Settings'
//!   sliders (SPEC §7, A-1): one preview, or the width from 260 to 400 pt
//!   then the speed from 20 to 60 pt/s, a notch every 0.8 s, like a slider
//!   being dragged;
//! - `tinydial --osd-remote FILE` (macOS and Windows): reads commands from FILE
//!   (one per line, the file is emptied once read) to drive the bubble for
//!   screen captures; see [`remote`];
//! - `tinydial --osd-acrylic-spike` (Windows): three test windows with
//!   Windows' acrylic blur, for 15 s (`osd::acrylic_spike`);
//! - `tinydial --tray-remote FILE` (macOS and Windows): reads commands from
//!   FILE, like `--osd-remote`, to show the tray menu and icon in each of
//!   their states for screen captures; see [`tray_remote`];
//! - `tinydial --settings-remote FILE` (macOS): reads commands from FILE, like
//!   `--osd-remote`, to show the Settings window in each tab, theme and
//!   layout for screen captures; see [`settings_remote`];
//! - `tinydial --dev-actions "vol+ vol+ vol- playpause playpause next prev"`
//!   (also `mute`, `shuffle`, `repeat`, and `slider:N` for the menu's
//!   volume slider):
//!   once the players are known (startup discovery done), sends these
//!   actions to the controller as if their shortcuts were pressed, to check
//!   the whole pipeline on the real players without the keyboard. The
//!   shortcuts keep working meanwhile.
//!
//! The OSD tools start 2 s after launch and show bubbles even if the OSD is
//! turned off in the config.

use std::thread;
use std::time::Duration;

use tauri::AppHandle;
use tracing::{info, warn};

use crate::config;
use crate::messages::Text;
use crate::osd::{self, OsdContent, OsdIcon};
use crate::player::Player;
use crate::shortcuts::{Action, RepeatTiming};

const DEMO_FLAG: &str = "--osd-demo";
const RAMP_FLAG: &str = "--osd-ramp";
const ACTIONS_FLAG: &str = "--dev-actions";
const PREVIEW_FLAG: &str = "--osd-preview";
#[cfg(windows)]
const ACRYLIC_FLAG: &str = "--osd-acrylic-spike";
#[cfg(any(target_os = "macos", windows))]
const REMOTE_FLAG: &str = "--osd-remote";
#[cfg(any(target_os = "macos", windows))]
const TRAY_REMOTE_FLAG: &str = "--tray-remote";
#[cfg(target_os = "macos")]
const SETTINGS_REMOTE_FLAG: &str = "--settings-remote";
const START_AFTER: Duration = Duration::from_secs(2);
/// `--dev-actions` waits at most this long for the startup discovery.
const READY_TIMEOUT: Duration = Duration::from_secs(15);
/// Between the presses of `vol+*N`: the keyboard repeat interval (SPEC §4).
const HOLD_INTERVAL: Duration = Duration::from_millis(87);

/// Starts the tools asked for on the command line.
pub fn start_if_requested(app: &AppHandle, player: Option<&Player>) {
    let has = |flag: &str| std::env::args().any(|arg| arg == flag);
    if has(DEMO_FLAG) {
        spawn(app, demo);
    }
    if has(RAMP_FLAG) {
        spawn(app, ramp);
    }
    if has(PREVIEW_FLAG) {
        let values: Vec<u16> = std::env::args()
            .skip_while(|arg| arg != PREVIEW_FLAG)
            .skip(1)
            .take(2)
            .map_while(|arg| arg.parse().ok())
            .collect();
        let app = app.clone();
        thread::spawn(move || {
            thread::sleep(START_AFTER);
            preview(&app, &values);
        });
    }
    #[cfg(windows)]
    if has(ACRYLIC_FLAG) {
        let app = app.clone();
        thread::spawn(move || {
            thread::sleep(START_AFTER);
            let _ = app.run_on_main_thread(osd::acrylic_spike::show);
            thread::sleep(Duration::from_secs(15));
            let _ = app.run_on_main_thread(osd::acrylic_spike::close);
        });
    }
    #[cfg(any(target_os = "macos", windows))]
    if let Some(path) = std::env::args().skip_while(|arg| arg != REMOTE_FLAG).nth(1) {
        let app = app.clone();
        thread::spawn(move || remote(&app, std::path::Path::new(&path)));
    }
    #[cfg(any(target_os = "macos", windows))]
    if let Some(path) = std::env::args().skip_while(|arg| arg != TRAY_REMOTE_FLAG).nth(1) {
        let app = app.clone();
        thread::spawn(move || tray_remote(&app, std::path::Path::new(&path)));
    }
    #[cfg(target_os = "macos")]
    if let Some(path) = std::env::args().skip_while(|arg| arg != SETTINGS_REMOTE_FLAG).nth(1) {
        let app = app.clone();
        thread::spawn(move || settings_remote(&app, std::path::Path::new(&path)));
    }
    let script = std::env::args().skip_while(|arg| arg != ACTIONS_FLAG).nth(1);
    if let Some(script) = script {
        match (parse_actions(&script), player) {
            (Ok(steps), Some(player)) => {
                let player = player.clone();
                thread::spawn(move || play(&player, &steps));
            }
            (Ok(_), None) => warn!("{ACTIONS_FLAG}: no player controller"),
            (Err(e), _) => warn!("{ACTIONS_FLAG} \"{script}\": {e}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Press(Action),
    /// The menu's volume slider at this value.
    Slider(u8),
    Wait(Duration),
}

/// Parses `--dev-actions`: words separated by spaces, among `vol+`, `vol-`,
/// `playpause`, `next`, `prev`, `mute`, `shuffle`, `repeat`, optionally
/// followed by `*N` to press N times at the keyboard repeat rate (a held
/// key), `slider:N` (the menu's volume slider at N %) and `wait:MS`. Each
/// action is followed by a pause long enough to see its effect (the new
/// title after Next or Previous).
fn parse_actions(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for word in text.split_whitespace() {
        if let Some(ms) = word.strip_prefix("wait:") {
            let ms = ms.parse().map_err(|_| format!("bad delay in \"{word}\""))?;
            steps.push(Step::Wait(Duration::from_millis(ms)));
            continue;
        }
        if let Some(value) = word.strip_prefix("slider:") {
            let value: u8 = value.parse().ok().filter(|v| *v <= 100).ok_or_else(|| format!("bad volume in \"{word}\""))?;
            steps.push(Step::Slider(value));
            steps.push(Step::Wait(HOLD_INTERVAL));
            continue;
        }
        let (name, count) = match word.split_once('*') {
            Some((name, count)) => {
                let count: u32 = count.parse().map_err(|_| format!("bad count in \"{word}\""))?;
                (name, count.max(1))
            }
            None => (word, 1),
        };
        let action = match name {
            "vol+" => Action::VolumeUp,
            "vol-" => Action::VolumeDown,
            "playpause" => Action::PlayPause,
            "next" => Action::NextTrack,
            "prev" => Action::PrevTrack,
            "mute" => Action::Mute,
            "shuffle" => Action::Shuffle,
            "repeat" => Action::Repeat,
            _ => return Err(format!("unknown action \"{name}\"")),
        };
        for n in 1..=count {
            steps.push(Step::Press(action));
            steps.push(Step::Wait(if n < count { HOLD_INTERVAL } else { pause_after(action) }));
        }
    }
    Ok(steps)
}

/// Long enough to see the result: the new title comes within 2 s of Next or
/// Previous, and `next prev` must stay under 3 s of play, or Previous would
/// restart the new track instead of going back.
fn pause_after(action: Action) -> Duration {
    Duration::from_millis(match action {
        Action::VolumeUp | Action::VolumeDown => 400,
        Action::PlayPause | Action::Mute | Action::Shuffle | Action::Repeat => 1500,
        Action::NextTrack | Action::PrevTrack => 2500,
    })
}

fn play(player: &Player, steps: &[Step]) {
    if !player.wait_ready(READY_TIMEOUT) {
        warn!("dev actions: players still unknown after {READY_TIMEOUT:?}, starting anyway");
    }
    info!("dev actions: {} steps", steps.len());
    for step in steps {
        match *step {
            Step::Press(action) => {
                info!("dev actions: {action}");
                player.send(action);
            }
            Step::Slider(value) => {
                info!("dev actions: slider {value}");
                player.set_volume(value);
            }
            Step::Wait(delay) => thread::sleep(delay),
        }
    }
    info!("dev actions: done");
}

fn spawn(app: &AppHandle, tool: fn(&AppHandle)) {
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(START_AFTER);
        tool(&app);
    });
}

/// Bubbles of every kind, each followed by its pause in ms.
fn demo_contents() -> Vec<(OsdContent, u64)> {
    let volume = |percent| OsdContent::Volume { percent, player: "Arc Ultra + One (Sonos)".into() };
    let message = |icon, text: &str| OsdContent::Message { icon, text: text.into() };
    let track = |title: &str, artist: &str| OsdContent::Track {
        icon: OsdIcon::Next,
        title: title.into(),
        artist: Some(artist.into()),
    };
    vec![
        (volume(45), 1500),
        (volume(0), 1500),
        (message(OsdIcon::Pause, Text::Paused.get()), 1500),
        (message(OsdIcon::Play, Text::Playing.get()), 1500),
        (message(OsdIcon::Previous, Text::StartOfTrack.get()), 1500),
        (track("Les Nuits de juillet", "Camille Arden"), 3500),
        (track(Text::PreviewTitle.get(), osd::PREVIEW_ARTIST), 7500),
        (track("Tout recommencer", "Alma Duo, Théo Ruiz, Orchestre national de Lille"), 7500),
        (track("Interlude (Live at Salle Pleyel, 2019 Remaster)", "Quartet Nord, Ensemble Vauban et Léa Morel"), 7500),
        (OsdContent::Error(Text::SpotifyNotResponding.get().into()), 3500),
        (OsdContent::Error(Text::SpotifyNotPermitted.get().into()), 3500),
    ]
}

fn demo(app: &AppHandle) {
    for (content, pause) in demo_contents() {
        info!("osd demo: {content:?}");
        osd::show_always(app, content);
        thread::sleep(Duration::from_millis(pause));
    }
}

fn ramp(app: &AppHandle) {
    let timing = RepeatTiming::current();
    info!("osd ramp: delay {:?}, interval {:?}", timing.delay, timing.interval);
    let volume = |percent| OsdContent::Volume { percent, player: "Spotify".into() };
    osd::show_always(app, volume(0));
    thread::sleep(timing.delay);
    for step in 1..=20 {
        osd::show_always(app, volume(step * 5));
        thread::sleep(timing.interval);
    }
}

/// One preview at `[width, speed]`, or a sweep of both sliders.
fn preview(app: &AppHandle, values: &[u16]) {
    if let [width, speed] = *values {
        info!("osd preview: {width} pt, {speed} pt/s");
        osd::preview(app, width, speed);
        return;
    }
    let notch = Duration::from_millis(800);
    for width in (config::OSD_WIDTH_MIN..=config::OSD_WIDTH_MAX).step_by(20) {
        info!("osd preview: width {width} pt");
        osd::preview(app, width, 35);
        thread::sleep(notch);
    }
    thread::sleep(Duration::from_secs(7));
    for speed in (config::OSD_SCROLL_SPEED_MIN..=config::OSD_SCROLL_SPEED_MAX).step_by(5) {
        info!("osd preview: speed {speed} pt/s");
        osd::preview(app, 280, speed);
        thread::sleep(notch);
    }
}

/// Drives the bubble from a file, for screen captures. Commands, one per line:
/// - `volume N [PLAYER…]`, `pause`, `play`, `start`, `next`, `previous`,
///   `muted`, `shuffle on|off`, `repeat on|off` (G1), `track TITLE |
///   ARTIST`, `title TITLE`, `error TEXT`, `preview WIDTH SPEED`; `error KEY`
///   shows a text of the table (`error NoPlayer`) in the app's language;
/// - `hold on|off`: show the last bubble again every 0.8 s, so it stays;
/// - `width N`, `speed N`, `player on|off`: the bubble's settings, for this
///   run only (the config is not touched); `style config` goes back to it;
/// - `light`, `dark`, `system`: force the bubble's appearance (to compare);
/// - `backdrop white|black|IMAGE|none`: a known background under the bubble
///   (Windows: `white`, `black` and `none` only);
/// - `menu SECONDS` (macOS): a system menu next to the bubble, as a reference.
#[cfg(any(target_os = "macos", windows))]
fn remote(app: &AppHandle, path: &std::path::Path) {
    let mut last: Option<OsdContent> = None;
    let mut hold = false;
    let mut style: Option<osd::Style> = None;
    let mut last_show = std::time::Instant::now();
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if !text.trim().is_empty() {
            let _ = std::fs::write(path, "");
        }
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            info!("osd remote: {line}");
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            let on_main = |f: Box<dyn FnOnce() + Send>| {
                let _ = app.run_on_main_thread(f);
            };
            let mut current = style.unwrap_or_else(|| osd::Style::current(app));
            let content = match word {
                "volume" => {
                    let (n, player) = rest.split_once(' ').unwrap_or((rest, "Arc Ultra + One (Sonos)"));
                    Some(OsdContent::Volume { percent: n.parse().unwrap_or(45), player: player.into() })
                }
                "pause" => Some(OsdContent::Message { icon: OsdIcon::Pause, text: Text::Paused.get().into() }),
                "play" => Some(OsdContent::Message { icon: OsdIcon::Play, text: Text::Playing.get().into() }),
                "start" => Some(OsdContent::Message { icon: OsdIcon::Previous, text: Text::StartOfTrack.get().into() }),
                "next" => Some(OsdContent::Message { icon: OsdIcon::Next, text: Text::Next.get().into() }),
                "previous" => Some(OsdContent::Message { icon: OsdIcon::Previous, text: Text::Previous.get().into() }),
                "muted" => Some(OsdContent::Message { icon: OsdIcon::Muted, text: Text::Muted.get().into() }),
                "shuffle" | "repeat" => {
                    let text = match (word, rest == "on") {
                        ("shuffle", true) => Text::ShuffleOn,
                        ("shuffle", false) => Text::ShuffleOff,
                        (_, true) => Text::RepeatOn,
                        (_, false) => Text::RepeatOff,
                    };
                    let icon = if word == "shuffle" { OsdIcon::Shuffle } else { OsdIcon::Repeat };
                    Some(OsdContent::Message { icon, text: text.get().into() })
                }
                "track" => {
                    let (title, artist) = rest.split_once(" | ").unwrap_or((rest, ""));
                    Some(OsdContent::Track { icon: OsdIcon::Next, title: title.into(), artist: Some(artist.into()) })
                }
                "title" => Some(OsdContent::Track { icon: OsdIcon::Next, title: rest.into(), artist: None }),
                // A key of the table (`error NoPlayer`) shows its text in the app's language.
                "error" => Some(OsdContent::Error(Text::from_key(rest).map_or_else(|| rest.to_owned(), |t| t.get().to_owned()))),
                "preview" => {
                    let mut values = rest.split_whitespace().map(|v| v.parse().unwrap_or(0));
                    let (width, speed) = (values.next().unwrap_or(280), values.next().unwrap_or(35));
                    osd::preview(app, width, speed);
                    last = None;
                    None
                }
                "hold" => {
                    hold = rest == "on";
                    None
                }
                "width" | "speed" | "player" => {
                    match word {
                        "width" => current.width = rest.parse().unwrap_or(280.0),
                        "speed" => current.scroll_speed = rest.parse().unwrap_or(35.0),
                        _ => current.show_player = rest == "on",
                    }
                    style = Some(current);
                    None
                }
                "style" => {
                    style = None;
                    None
                }
                "hide" => {
                    last = None;
                    None
                }
                "light" | "dark" | "system" => {
                    let dark = match word {
                        "light" => Some(false),
                        "dark" => Some(true),
                        _ => None,
                    };
                    on_main(Box::new(move || osd::remote_appearance(dark)));
                    None
                }
                "backdrop" => {
                    let kind = rest.to_owned();
                    on_main(Box::new(move || osd::remote_backdrop(&kind)));
                    None
                }
                #[cfg(target_os = "macos")]
                "menu" => {
                    let seconds: f64 = rest.parse().unwrap_or(4.0);
                    on_main(Box::new(move || osd::remote_menu(seconds)));
                    None
                }
                _ => {
                    warn!("osd remote: unknown command {line:?}");
                    None
                }
            };
            if let Some(content) = content {
                osd::show_with(app, content.clone(), style.unwrap_or_else(|| osd::Style::current(app)));
                last = Some(content);
                last_show = std::time::Instant::now();
            }
        }
        if let Some(content) = last.as_ref().filter(|_| hold) {
            if last_show.elapsed() >= Duration::from_millis(800) {
                osd::show_with(app, content.clone(), style.unwrap_or_else(|| osd::Style::current(app)));
                last_show = std::time::Instant::now();
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Step {
        Step::Wait(Duration::from_millis(n))
    }

    #[test]
    fn parses_actions_with_their_pauses() {
        let steps = parse_actions(" vol+  playpause next prev vol- ").unwrap();
        assert_eq!(
            steps,
            [
                Step::Press(Action::VolumeUp),
                ms(400),
                Step::Press(Action::PlayPause),
                ms(1500),
                Step::Press(Action::NextTrack),
                ms(2500),
                Step::Press(Action::PrevTrack),
                ms(2500),
                Step::Press(Action::VolumeDown),
                ms(400),
            ]
        );
    }

    #[test]
    fn repeats_at_the_keyboard_rate_and_waits() {
        let steps = parse_actions("vol-*3 wait:250").unwrap();
        let hold = Step::Wait(HOLD_INTERVAL);
        let down = Step::Press(Action::VolumeDown);
        assert_eq!(steps, [down, hold, down, hold, down, ms(400), ms(250)]);
    }

    #[test]
    fn rejects_unknown_words() {
        assert!(parse_actions("vol+ like").unwrap_err().contains("like"));
        assert!(parse_actions("slider:101").is_err());
        assert!(parse_actions("vol+*x").is_err());
        assert!(parse_actions("wait:soon").is_err());
        assert_eq!(parse_actions("").unwrap(), []);
    }
}

/// `--tray-remote FILE`: one command per line, the file emptied once read.
/// After the first command other than `open`, the controller's own updates
/// are ignored.
/// - `view NAME`: a preset, among `playing`, `paused`, `searching`,
///   `noplayer`, `unreachable`, `tv`, `error`, `automation`, `localnet`,
///   `muted` (G1), `connect` (shuffle and repeat locked), `mediakeys` (G2);
/// - `volume N` or `volume none`: the target's volume;
/// - `mute on|off`, `shuffle on|off|none`, `repeat on|off|none` (G1);
/// - `track TITLE | ARTIST`, `track TITLE` or `track none`, `player NAME`:
///   the lines cut to the menu's width (G1);
/// - `error TEXT` or `error none`; `osd on|off` (the warning icon shows on an
///   error with the OSD off);
/// - `open SECONDS` (macOS): opens the menu, as a click does, for that long,
///   and writes the menu's window number and the icon's frame next to FILE
///   (extension `.out`), for `screencapture`; on Windows, a click opens it;
/// - `locate`: writes the icon's frame there (Windows: in physical pixels of
///   the virtual screen), and on macOS the menu's size (`size W H`) and the
///   icon's image next to FILE (extension `.png`, the icon even hidden by a
///   menu bar manager), without opening the menu;
/// - `drift mute|shuffle|repeat` (macOS): switches that check line on screen
///   only, as the menu once did by itself (the next refresh sets it back).
#[cfg(any(target_os = "macos", windows))]
fn tray_remote(app: &AppHandle, path: &std::path::Path) {
    use crate::tray::{self, Header, NowPlaying, Transport, TrayView};
    let target = |volume| Header::Target { name: "Arc Ultra + One (Sonos)".into(), volume, muted: false };
    let preset = |name: &str| -> Option<TrayView> {
        let playing = TrayView {
            header: target(Some(45)),
            track: Some(NowPlaying { title: "Les Nuits de juillet".into(), artist: Some("Camille Arden".into()) }),
            transport: Transport::Playing,
            shuffle: Some(true),
            repeat: Some(false),
            ..TrayView::default()
        };
        Some(match name {
            "playing" => playing,
            "paused" => TrayView {
                header: Header::Target { name: "Spotify".into(), volume: Some(30), muted: false },
                transport: Transport::Paused,
                ..playing
            },
            "searching" => TrayView::default(),
            "noplayer" => TrayView { header: Header::NoTarget(Text::NoPlayer.get()), ..TrayView::default() },
            "unreachable" => TrayView { header: Header::NoTarget(Text::SonosUnreachable.get()), ..TrayView::default() },
            "tv" => TrayView { track: None, transport: Transport::NoControls, ..playing },
            "connect" => TrayView { switches_locked: true, ..playing },
            "error" => TrayView { error: Some(Text::SonosUnreachable.get().into()), ..playing },
            "automation" => TrayView {
                header: Header::Target { name: "Spotify".into(), volume: None, muted: false },
                track: None,
                transport: Transport::Unknown,
                automation_denied: true,
                ..playing
            },
            "localnet" => TrayView {
                header: Header::Target { name: "Spotify".into(), volume: Some(30), muted: false },
                local_network_denied: true,
                ..playing
            },
            "muted" => TrayView {
                header: Header::Target { name: "Spotify".into(), volume: Some(0), muted: true },
                transport: Transport::Paused,
                ..playing
            },
            "mediakeys" => TrayView { accessibility_missing: true, ..playing },
            _ => return None,
        })
    };
    let mut view = preset("playing").expect("a preset");
    let mut osd = true;
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if !text.trim().is_empty() {
            let _ = std::fs::write(path, "");
        }
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            info!("tray remote: {line}");
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            match word {
                "view" => match preset(rest) {
                    Some(preset) => view = preset,
                    None => warn!("tray remote: unknown view {rest:?}"),
                },
                "volume" => {
                    if let Header::Target { volume, .. } = &mut view.header {
                        *volume = rest.parse().ok();
                    }
                }
                "mute" => {
                    if let Header::Target { muted, .. } = &mut view.header {
                        *muted = rest == "on";
                    }
                }
                "shuffle" => view.shuffle = flag(rest),
                "repeat" => view.repeat = flag(rest),
                "track" => {
                    view.track = (rest != "none").then(|| {
                        let (title, artist) = rest.split_once(" | ").map_or((rest, None), |(t, a)| (t, Some(a.to_owned())));
                        NowPlaying { title: title.to_owned(), artist }
                    });
                }
                "player" => {
                    if let Header::Target { name, .. } = &mut view.header {
                        *name = rest.to_owned();
                    }
                }
                "error" => view.error = (rest != "none").then(|| rest.to_owned()),
                "osd" => osd = rest != "off",
                "locate" => {
                    #[cfg(target_os = "macos")]
                    tray::remote_locate_icon(path.with_extension("out"));
                    #[cfg(windows)]
                    tray::remote_locate_icon(app, path.with_extension("out"));
                    continue;
                }
                "drift" => {
                    #[cfg(target_os = "macos")]
                    tray::remote_drift(rest.to_owned());
                    #[cfg(windows)]
                    warn!("tray remote: `drift` is macOS only");
                    continue;
                }
                "open" => {
                    #[cfg(target_os = "macos")]
                    tray::remote_open_menu(app, rest.parse().unwrap_or(4.0), path.with_extension("out"));
                    #[cfg(windows)]
                    warn!("tray remote: `open` is macOS only, a click on the icon opens the menu");
                    continue;
                }
                _ => {
                    warn!("tray remote: unknown command {line:?}");
                    continue;
                }
            }
            tray::remote_start();
            tray::remote_show(app, &view, osd);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// `on`, `off`, or anything else for unknown.
#[cfg(any(target_os = "macos", windows))]
fn flag(text: &str) -> Option<bool> {
    match text {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// `--settings-remote FILE`: one command per line, FILE emptied once read.
/// - `open`, `close`: the Settings window;
/// - `tab NAME`: `players`, `api`, `shortcuts` or `general`;
/// - `theme light|dark|system`: the window's appearance only;
/// - `variant windows|macos|system`: the layout (the window opens again);
/// - `sonos demo|searching|none|denied|off`: what Players shows of the
///   Sonos, as the controller would (the shell has no local network);
/// - `frame`: writes the window's frame in points, `x,y,w,h`, then its
///   number on a second line, next to FILE (extension `.out`), for
///   `screencapture -R` or `screencapture -l` (the window even covered).
#[cfg(target_os = "macos")]
fn settings_remote(app: &AppHandle, path: &std::path::Path) {
    use crate::player::SonosView;
    use crate::settings::{self, Variant};
    use tauri::Theme;

    let demo = || -> SonosView {
        let line = |name: &str, state, address: &str, speakers| crate::player::SonosLine {
            name: name.into(),
            state,
            address: address.into(),
            speakers,
        };
        SonosView {
            enabled: true,
            groups: vec![
                line("Arc Ultra + One", crate::player::SonosLineState::Playing, "192.168.1.24", 2),
                line("Cuisine", crate::player::SonosLineState::Paused, "192.168.1.31", 1),
            ],
            ..SonosView::default()
        }
    };
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if !text.trim().is_empty() {
            let _ = std::fs::write(path, "");
        }
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            info!("settings remote: {line}");
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            let main = app.clone();
            match word {
                "open" => {
                    let _ = app.run_on_main_thread(move || settings::open(&main));
                }
                "close" => {
                    let _ = app.run_on_main_thread(move || settings::set_variant(&main, None));
                }
                "tab" => settings::show_tab(app, rest),
                "theme" => {
                    let theme = match rest {
                        "dark" => Some(Theme::Dark),
                        "light" => Some(Theme::Light),
                        _ => None,
                    };
                    let _ = app.run_on_main_thread(move || settings::set_theme(&main, theme));
                }
                "variant" => {
                    let variant = match rest {
                        "windows" => Some(Variant::Windows),
                        "macos" => Some(Variant::Macos),
                        _ => None,
                    };
                    let _ = app.run_on_main_thread(move || {
                        settings::set_variant(&main, variant);
                        settings::open(&main);
                    });
                }
                "sonos" => {
                    let view = match rest {
                        "demo" => demo(),
                        "searching" => SonosView { enabled: true, searching: true, ..SonosView::default() },
                        "none" => SonosView { enabled: true, ..SonosView::default() },
                        "denied" => SonosView { enabled: true, local_network_denied: true, ..SonosView::default() },
                        _ => SonosView::default(),
                    };
                    settings::sonos_changed(app, view);
                }
                "frame" => {
                    let (sender, receiver) = std::sync::mpsc::channel();
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        let _ = sender.send(settings::frame(&handle));
                    });
                    let frame = receiver
                        .recv_timeout(Duration::from_secs(2))
                        .ok()
                        .flatten()
                        .map(|(x, y, w, h, number)| format!("{},{},{},{}\n{number}\n", x.round(), y.round(), w.round(), h.round()))
                        .unwrap_or_default();
                    let _ = std::fs::write(path.with_extension("out"), frame);
                }
                _ => warn!("settings remote: unknown command {line:?}"),
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}
