//! The tray menu on neither macOS nor Windows (out of scope, SPEC §1, but
//! kept compiling): Tauri's menu, with the same lines as on macOS but
//! without icons, the artist on the title's line, and the shortcuts as menu
//! accelerators. The icon stays the fixed knob. No volume slider: a native
//! menu cannot hold one (SPEC §6); Mute, Shuffle and Repeat are check lines.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButtonState, TrayIconEvent};
use tauri::Wry;
use tauri_plugin_global_shortcut::{Modifiers, Shortcut};
use tracing::warn;

use super::{IconChoice, MenuSpec, PlayPauseLine, TrayEvent};
use crate::messages::Text;
use crate::shortcuts::Action;

struct Tray {
    menu: Menu<Wry>,
    error: MenuItem<Wry>,
    track: MenuItem<Wry>,
    player: MenuItem<Wry>,
    mute: CheckMenuItem<Wry>,
    previous: MenuItem<Wry>,
    play_pause: MenuItem<Wry>,
    next: MenuItem<Wry>,
    shuffle: CheckMenuItem<Wry>,
    repeat: CheckMenuItem<Wry>,
    error_shown: bool,
    track_shown: bool,
    shown: Option<MenuSpec>,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    static PENDING: RefCell<(Option<MenuSpec>, Option<Vec<(Action, Shortcut)>>)> = const { RefCell::new((None, None)) };
}

pub fn install(tray: &tauri::tray::TrayIcon, on_event: Box<dyn Fn(TrayEvent) + Send>) -> tauri::Result<()> {
    let app = tray.app_handle();
    let item = |id: &str, text: &str, enabled: bool| MenuItem::with_id(app, id, text, enabled, None::<&str>);
    let error = item("error", "", false)?;
    let track = item("track", "", false)?;
    let player = item("player", Text::Searching.get(), false)?;
    let previous = item("previous", Text::Previous.get(), false)?;
    let play_pause = item("play_pause", Text::Play.get(), false)?;
    let next = item("next", Text::Next.get(), false)?;
    let check = |id: &str, text: &str| CheckMenuItem::with_id(app, id, text, false, false, None::<&str>);
    let mute = check("mute", Text::MenuMute.get())?;
    let shuffle = check("shuffle", Text::Shuffle.get())?;
    let repeat = check("repeat", Text::Repeat.get())?;
    let settings = item("settings", Text::Settings.get(), true)?;
    let log = item("open_log", Text::OpenLog.get(), true)?;
    let updates = item("updates", Text::Updates.get(), true)?;
    let quit = item("quit", Text::Quit.get(), true)?;
    let menu = Menu::with_items(
        app,
        &[
            &player,
            &mute,
            &PredefinedMenuItem::separator(app)?,
            &previous,
            &play_pause,
            &next,
            &PredefinedMenuItem::separator(app)?,
            &shuffle,
            &repeat,
            &PredefinedMenuItem::separator(app)?,
            &settings,
            &log,
            &updates,
            &quit,
        ],
    )?;
    tray.set_menu(Some(menu.clone()))?;

    let on_event = Arc::new(Mutex::new(on_event));
    let send = move |event| (on_event.lock().unwrap_or_else(PoisonError::into_inner))(event);
    let send_menu = send.clone();
    app.on_menu_event(move |_app, event| {
        let event = match event.id().as_ref() {
            "previous" => TrayEvent::Command(Action::PrevTrack),
            "play_pause" => TrayEvent::Command(Action::PlayPause),
            "next" => TrayEvent::Command(Action::NextTrack),
            "mute" | "shuffle" | "repeat" => {
                // Windows checks the line at the click: the player's answer
                // decides, the line shows the state known until then.
                restore_checks();
                match event.id().as_ref() {
                    "mute" => TrayEvent::Command(Action::Mute),
                    "shuffle" => TrayEvent::Command(Action::Shuffle),
                    _ => TrayEvent::Command(Action::Repeat),
                }
            }
            "settings" => TrayEvent::Settings,
            "open_log" => TrayEvent::OpenLog,
            "updates" => TrayEvent::Updates,
            "quit" => TrayEvent::Quit,
            _ => return,
        };
        send_menu(event);
    });
    // No « menu will open » event here: a click on the icon comes first.
    app.on_tray_icon_event(move |_app, event| {
        if let TrayIconEvent::Click { button_state: MouseButtonState::Down, .. } = event {
            send(TrayEvent::Opened);
        }
    });

    TRAY.with(|t| {
        *t.borrow_mut() = Some(Tray {
            menu,
            error,
            track,
            player,
            mute,
            previous,
            play_pause,
            next,
            shuffle,
            repeat,
            error_shown: false,
            track_shown: false,
            shown: None,
        })
    });
    let (spec, shortcuts) = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    if let Some(shortcuts) = shortcuts {
        set_shortcuts(shortcuts);
    }
    if let Some(spec) = spec {
        apply(spec, IconChoice { step: None, warning: false });
    }
    Ok(())
}

/// Shows `spec`. On the main thread. The icon does not change yet. (No
/// waiting for the refresh here: the menu opens with the click.)
pub fn apply(spec: MenuSpec, _icon: IconChoice) {
    TRAY.with(|t| match t.borrow_mut().as_mut() {
        Some(tray) => {
            if tray.shown.as_ref() != Some(&spec) {
                if let Err(e) = tray.apply(&spec) {
                    warn!("cannot update the tray menu: {e}");
                }
                tray.shown = Some(spec);
            }
        }
        None => PENDING.with(|p| p.borrow_mut().0 = Some(spec)),
    });
}

/// Sets the check lines back to the state shown. On the main thread.
fn restore_checks() {
    TRAY.with(|t| {
        if let Some(tray) = t.borrow().as_ref() {
            let shown = tray.shown.as_ref();
            for (item, checked) in [
                (&tray.mute, shown.is_some_and(|s| s.muted)),
                (&tray.shuffle, shown.is_some_and(|s| s.shuffle)),
                (&tray.repeat, shown.is_some_and(|s| s.repeat)),
            ] {
                if let Err(e) = item.set_checked(checked) {
                    warn!("tray menu: cannot set a check line: {e}");
                }
            }
        }
    });
}

/// Shows the shortcuts as accelerators. On the main thread.
pub fn set_shortcuts(shortcuts: Vec<(Action, Shortcut)>) {
    TRAY.with(|t| match t.borrow().as_ref() {
        Some(tray) => {
            let text = |action| shortcuts.iter().find(|(a, _)| *a == action).map(|(_, s)| accelerator(s));
            for (action, item) in
                [(Action::PrevTrack, &tray.previous), (Action::PlayPause, &tray.play_pause), (Action::NextTrack, &tray.next)]
            {
                if let Err(e) = item.set_accelerator(text(action).as_deref()) {
                    warn!("tray menu: cannot show the shortcut of {action}: {e}");
                }
            }
            for (action, item) in [(Action::Mute, &tray.mute), (Action::Shuffle, &tray.shuffle), (Action::Repeat, &tray.repeat)] {
                if let Err(e) = item.set_accelerator(text(action).as_deref()) {
                    warn!("tray menu: cannot show the shortcut of {action}: {e}");
                }
            }
        }
        None => PENDING.with(|p| p.borrow_mut().1 = Some(shortcuts)),
    });
}

/// « Ctrl+Alt+Shift+ArrowRight », for muda.
fn accelerator(shortcut: &Shortcut) -> String {
    let mut parts = Vec::new();
    for (flag, name) in [
        (Modifiers::CONTROL, "Ctrl"),
        (Modifiers::ALT, "Alt"),
        (Modifiers::SHIFT, "Shift"),
        (Modifiers::SUPER, "Super"),
    ] {
        if shortcut.mods.contains(flag) {
            parts.push(name.to_owned());
        }
    }
    parts.push(shortcut.key.to_string());
    parts.join("+")
}

impl Tray {
    fn apply(&mut self, spec: &MenuSpec) -> tauri::Result<()> {
        // The error line first, then the title: optional lines are inserted
        // and removed, Tauri's menu cannot hide them.
        match &spec.error {
            Some(error) => {
                self.error.set_text(error)?;
                if !self.error_shown {
                    self.menu.insert(&self.error, 0)?;
                    self.error_shown = true;
                }
            }
            None if self.error_shown => {
                self.menu.remove(&self.error)?;
                self.error_shown = false;
            }
            None => {}
        }
        match &spec.track {
            Some(track) => {
                let line = match &track.artist {
                    Some(artist) => format!("{} – {artist}", track.title),
                    None => track.title.clone(),
                };
                self.track.set_text(line)?;
                if !self.track_shown {
                    self.menu.insert(&self.track, usize::from(self.error_shown))?;
                    self.track_shown = true;
                }
            }
            None if self.track_shown => {
                self.menu.remove(&self.track)?;
                self.track_shown = false;
            }
            None => {}
        }
        self.player.set_text(&spec.player)?;
        // A click checks the line itself: always set it back to the state.
        for (item, enabled, checked) in [
            (&self.mute, spec.mute_enabled, spec.muted),
            (&self.shuffle, spec.shuffle_enabled, spec.shuffle),
            (&self.repeat, spec.repeat_enabled, spec.repeat),
        ] {
            item.set_enabled(enabled)?;
            item.set_checked(checked)?;
        }
        self.previous.set_enabled(spec.previous_enabled)?;
        self.next.set_enabled(spec.next_enabled)?;
        self.play_pause.set_enabled(spec.play_pause_enabled)?;
        self.play_pause.set_text(match spec.play_pause {
            PlayPauseLine::Play => Text::Play.get(),
            PlayPauseLine::Pause => Text::Pause.get(),
        })
    }
}
