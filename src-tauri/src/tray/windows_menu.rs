//! The Windows menu's lines, as data (SPEC §6): where each one is, its
//! Segoe Fluent icon and the colour of that icon, and how a text is written
//! in a Win32 menu. Pure, so tested on every OS; used by [`super::windows`].

use super::{MenuSpec, PlayPauseLine};

/// The menu's lines. The error and the title are there only when they have
/// something to say (Tauri's menu inserts and removes them, above the
/// others); the rest is [`FIXED`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Error,
    Track,
    Player,
    /// « Son coupé », a check line (G1).
    Mute,
    Previous,
    PlayPause,
    Next,
    /// « Lecture aléatoire » and « Répétition », check lines (G1).
    Shuffle,
    Repeat,
    Settings,
    Updates,
    Quit,
}

/// The menu below the error and the title, in its order, `None` for a
/// separator. [`super::windows`] builds the menu from it and [`position`]
/// counts in it, so that the icons cannot land on the wrong line.
pub const FIXED: [Option<Line>; 13] = [
    Some(Line::Player),
    Some(Line::Mute),
    None,
    Some(Line::Previous),
    Some(Line::PlayPause),
    Some(Line::Next),
    None,
    Some(Line::Shuffle),
    Some(Line::Repeat),
    None,
    Some(Line::Settings),
    Some(Line::Updates),
    Some(Line::Quit),
];

/// Every line, in the menu's order.
pub const LINES: [Line; 12] = [
    Line::Error,
    Line::Track,
    Line::Player,
    Line::Mute,
    Line::Previous,
    Line::PlayPause,
    Line::Next,
    Line::Shuffle,
    Line::Repeat,
    Line::Settings,
    Line::Updates,
    Line::Quit,
];

/// The colour of a line's icon, as its text: Windows greys the text of a
/// disabled line, not its image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ink {
    Text,
    Disabled,
    /// The orange alert of the error line (SPEC §6).
    Warning,
}

// Segoe Fluent Icons (Windows 11) and Segoe MDL2 Assets (Windows 10) share
// these code points; macOS's SF Symbols in brackets (SPEC §6).
pub const MUSIC_NOTE: char = '\u{EC4F}'; // music.note
pub const SPEAKERS: char = '\u{E7F5}'; // hifispeaker
pub const PREVIOUS: char = '\u{E892}'; // backward.fill
pub const PLAY: char = '\u{E768}'; // play.fill
pub const PAUSE: char = '\u{E769}'; // pause.fill
pub const NEXT: char = '\u{E893}'; // forward.fill
pub const SETTING: char = '\u{E713}'; // gearshape
pub const DOWNLOAD: char = '\u{E896}'; // arrow.down.circle
pub const POWER: char = '\u{E7E8}'; // power
pub const WARNING: char = '\u{E7BA}'; // exclamationmark.triangle

/// Win32 menus show no more of a title than this many characters (macOS
/// cuts it at the menu's width; a Win32 menu grows as wide as its text).
pub const MAX_CHARS: usize = 60;

/// Whether `line` is in the menu for `spec`.
pub fn shown(line: Line, spec: &MenuSpec) -> bool {
    match line {
        Line::Error => spec.error.is_some(),
        Line::Track => spec.track.is_some(),
        _ => true,
    }
}

/// The position of `line` in the menu, counting the separators, when the
/// error and title lines are shown or not.
pub fn position(line: Line, error: bool, track: bool) -> u32 {
    let above = u32::from(error) + u32::from(track);
    match line {
        Line::Error => 0,
        Line::Track => u32::from(error),
        _ => {
            let index = FIXED.iter().position(|&entry| entry == Some(line));
            above + index.expect("every line but the error and the title is in FIXED") as u32
        }
    }
}

/// The icon of `line` and its colour; none for the check lines, which show
/// their check mark (as on macOS, SPEC §6).
pub fn icon(line: Line, spec: &MenuSpec) -> Option<(char, Ink)> {
    let command = |enabled| if enabled { Ink::Text } else { Ink::Disabled };
    Some(match line {
        Line::Mute | Line::Shuffle | Line::Repeat => return None,
        Line::Error => (WARNING, Ink::Warning),
        // Information, not commands: greyed by Windows.
        Line::Track => (MUSIC_NOTE, Ink::Disabled),
        Line::Player => (SPEAKERS, Ink::Disabled),
        Line::Previous => (PREVIOUS, command(spec.previous_enabled)),
        Line::PlayPause => match spec.play_pause {
            PlayPauseLine::Play => (PLAY, command(spec.play_pause_enabled)),
            PlayPauseLine::Pause => (PAUSE, command(spec.play_pause_enabled)),
        },
        Line::Next => (NEXT, command(spec.next_enabled)),
        Line::Settings => (SETTING, Ink::Text),
        Line::Updates => (DOWNLOAD, command(spec.updates.enabled())),
        Line::Quit => (POWER, Ink::Text),
    })
}

/// `text` as a Win32 menu shows it as is: `&` doubled (alone, it underlines
/// the next letter), no tab (it starts the shortcut's column), at most
/// [`MAX_CHARS`] characters.
pub fn menu_text(text: &str) -> String {
    let flat: String = text.chars().map(|c| if c == '\t' || c.is_control() { ' ' } else { c }).collect();
    let clipped = if flat.chars().count() > MAX_CHARS {
        let mut cut: String = flat.chars().take(MAX_CHARS - 1).collect();
        cut.truncate(cut.trim_end().len());
        cut.push('…');
        cut
    } else {
        flat
    };
    clipped.replace('&', "&&")
}

/// A command and its shortcut, in the shortcut's column.
pub fn with_shortcut(name: &str, shortcut: Option<&str>) -> String {
    match shortcut {
        Some(shortcut) => format!("{name}\t{shortcut}"),
        None => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::{menu_spec, Header, NowPlaying, Transport, TrayView};

    fn playing() -> TrayView {
        TrayView {
            header: Header::Target { name: "Spotify".into(), volume: Some(40), muted: false },
            track: Some(NowPlaying { title: "Titre".into(), artist: None }),
            transport: Transport::Playing,
            ..TrayView::default()
        }
    }

    #[test]
    fn positions_follow_the_optional_lines() {
        assert_eq!(position(Line::Player, false, false), 0);
        assert_eq!(position(Line::Mute, false, false), 1);
        assert_eq!(position(Line::Previous, false, false), 3, "after the separator");
        assert_eq!(position(Line::Settings, false, false), 10);
        assert_eq!(position(Line::Updates, false, false), 11);
        assert_eq!(position(Line::Quit, false, false), 12, "the last line of the menu");
        assert_eq!(position(Line::Track, false, true), 0);
        assert_eq!(position(Line::Player, false, true), 1);
        assert_eq!(position(Line::Track, true, true), 1);
        assert_eq!(position(Line::Next, true, true), 7);
        assert_eq!(position(Line::Settings, true, false), 11);
        // Every line shown: positions 0 to 14 but the three separators.
        let all: Vec<u32> = LINES.iter().map(|&line| position(line, true, true)).collect();
        assert_eq!(all, [0, 1, 2, 3, 5, 6, 7, 9, 10, 12, 13, 14]);
    }

    /// The menu of SPEC §6 (« Ouvrir le journal » left it in D6): a line
    /// that is not in the menu shifted every icon below it by one.
    #[test]
    fn every_line_is_in_the_menu_once_and_in_order() {
        use Line::*;
        assert_eq!(
            FIXED,
            [
                Some(Player),
                Some(Mute),
                None,
                Some(Previous),
                Some(PlayPause),
                Some(Next),
                None,
                Some(Shuffle),
                Some(Repeat),
                None,
                Some(Settings),
                Some(Updates),
                Some(Quit),
            ]
        );
        let menu: Vec<Line> = [Error, Track].into_iter().chain(FIXED.iter().flatten().copied()).collect();
        assert_eq!(menu, LINES, "LINES is the menu's lines, no more");
        // Each position is the line's own, and the last one is the menu's last.
        for (n, entry) in FIXED.iter().enumerate() {
            if let Some(line) = entry {
                assert_eq!(position(*line, false, false), n as u32, "{line:?}");
                assert_eq!(position(*line, true, true), n as u32 + 2, "{line:?}");
            }
        }
        assert_eq!(position(Quit, true, true) as usize, 2 + FIXED.len() - 1);
    }

    #[test]
    fn the_shown_lines_follow_the_spec() {
        let spec = menu_spec(&playing());
        assert!(shown(Line::Track, &spec) && !shown(Line::Error, &spec));
        let failed = menu_spec(&TrayView { error: Some("Spotify ne répond pas".into()), track: None, ..playing() });
        assert!(shown(Line::Error, &failed) && !shown(Line::Track, &failed));
        assert!(LINES[2..].iter().all(|&line| shown(line, &failed)));
    }

    #[test]
    fn icons_follow_the_state() {
        let spec = menu_spec(&playing());
        assert_eq!(icon(Line::PlayPause, &spec), Some((PAUSE, Ink::Text)));
        assert_eq!(icon(Line::Next, &spec), Some((NEXT, Ink::Text)));
        assert_eq!(icon(Line::Player, &spec), Some((SPEAKERS, Ink::Disabled)));
        let none = menu_spec(&TrayView::default());
        assert_eq!(icon(Line::PlayPause, &none), Some((PLAY, Ink::Disabled)), "greyed without a player");
        assert_eq!(icon(Line::Previous, &none), Some((PREVIOUS, Ink::Disabled)));
        assert_eq!(icon(Line::Quit, &none), Some((POWER, Ink::Text)));
        assert_eq!(icon(Line::Error, &none), Some((WARNING, Ink::Warning)));
        for line in [Line::Mute, Line::Shuffle, Line::Repeat] {
            assert_eq!(icon(line, &spec), None, "{line:?}: its check mark");
        }
    }

    /// The updates line is greyed while the updater works (C6), its icon too.
    #[test]
    fn the_updates_icon_follows_its_line() {
        use crate::tray::UpdatesLine;
        let mut spec = menu_spec(&playing());
        assert_eq!(icon(Line::Updates, &spec), Some((DOWNLOAD, Ink::Text)));
        spec.updates = UpdatesLine::Downloading("0.2.0".into());
        assert_eq!(icon(Line::Updates, &spec), Some((DOWNLOAD, Ink::Disabled)));
        spec.updates = UpdatesLine::Install("0.2.0".into());
        assert_eq!(icon(Line::Updates, &spec), Some((DOWNLOAD, Ink::Text)));
    }

    #[test]
    fn menu_texts_are_shown_as_they_are() {
        assert_eq!(menu_text("Simon & Garfunkel"), "Simon && Garfunkel");
        assert_eq!(menu_text("Un\ttitre\n"), "Un titre ");
        let long = "x".repeat(80);
        let cut = menu_text(&long);
        assert_eq!(cut.chars().count(), MAX_CHARS);
        assert!(cut.ends_with('…'));
        assert_eq!(menu_text(&"é".repeat(MAX_CHARS)), "é".repeat(MAX_CHARS), "characters, not bytes");
        assert_eq!(with_shortcut("Suivant", Some("Ctrl+Alt+Maj+→")), "Suivant\tCtrl+Alt+Maj+→");
        assert_eq!(with_shortcut("Suivant", None), "Suivant");
    }
}
