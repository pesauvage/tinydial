//! The tray on Windows (SPEC §6): Tauri's menu with the lines of macOS and a
//! Segoe Fluent icon on each, and the icon that shows the volume.
//!
//! - Lines: Tauri's (muda's) items, their texts from [`super`]; the
//!   optional ones (error, title) are inserted and removed, Tauri's menu
//!   cannot hide them. Their images are set here on the menu's `HMENU`, by
//!   position ([`windows_menu`]): muda draws a custom icon at 16 px whatever
//!   the scale, these follow the taskbar's.
//! - Theme: the menu follows the Windows mode, as the taskbar it opens from
//!   does (`win_theme::set_menus_dark`), and so do its icons.
//! - Opening: `tray-icon` opens the menu when the button is released. The
//!   press comes first: its handler, on the main thread, asks for the
//!   refresh and waits for it ([`super::MENU_WAIT`] at most), so that the
//!   menu opens up to date, as on macOS.
//! - Shortcuts: written after a tab (« Suivant\tCtrl+Alt+Maj+→ »), in
//!   Tinydial's words ([`super::shortcut_text`]): muda's accelerators only work
//!   in a window's menu bar, and are written in English.
//! - Icon: [`windows_icon`], in the taskbar's colours and at its scale,
//!   drawn again when the Windows mode or the scale changes (a hidden window
//!   gets `WM_SETTINGCHANGE`; the scale is also read at each opening).

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, ContextMenu, IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconEvent};
use tauri::{AppHandle, Wry};
use tauri_plugin_global_shortcut::Shortcut;
use tracing::{debug, info, warn};
use windows::core::{w, Result as WinResult, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, FindWindowW, KillTimer, PostMessageW, RegisterClassExW, SetMenuItemInfoW,
    SetTimer, HMENU, MENUITEMINFOW, MIIM_BITMAP, WM_APP, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_SETTINGCHANGE,
    WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::windows_icon::{self, ORANGE_ON_DARK, ORANGE_ON_LIGHT};
use super::windows_menu::{self as lines, Ink, Line, LINES};
use super::{shortcut_text, IconChoice, MenuSpec, PlayPauseLine, TrayEvent};
use crate::messages::Text;
use crate::shortcuts::Action;
use crate::win_theme;

/// Posted to the hidden window when the theme changed while the tray was
/// busy: look again.
const WM_LOOK_AGAIN: u32 = WM_APP + 1;

/// Timers that look again a while after a scale or display change: the
/// broadcast comes before Explorer moves the taskbar to its new scale, so a
/// look at once still reads the old one (PC, 12/12: the icon stayed one
/// scale behind). Each fires once, in milliseconds.
const LOOK_LATER: [(usize, u32); 2] = [(1, 700), (2, 2500)];

/// A menu icon is 16 px at 100 %.
const MENU_ICON: u32 = 16;

/// The menu's colours (Windows 11's text colours, the bubble's orange).
#[derive(Clone, Copy)]
struct Rgba(u8, u8, u8, f32);

impl Rgba {
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: f32::from(self.0) / 255.0, g: f32::from(self.1) / 255.0, b: f32::from(self.2) / 255.0, a: self.3 }
    }
}

fn ink_color(ink: Ink, dark: bool) -> Rgba {
    match (ink, dark) {
        (Ink::Text, false) => Rgba(0, 0, 0, 0.894),
        (Ink::Text, true) => Rgba(255, 255, 255, 1.0),
        (Ink::Disabled, false) => Rgba(0, 0, 0, 0.361),
        (Ink::Disabled, true) => Rgba(255, 255, 255, 0.363),
        (Ink::Warning, false) => Rgba(0xFF, 0x95, 0x00, 1.0),
        (Ink::Warning, true) => Rgba(0xFF, 0x9F, 0x0A, 1.0),
    }
}

/// The Windows mode and the taskbar's scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    dark: bool,
    dpi: u32,
}

impl Look {
    fn now() -> Self {
        Self { dark: win_theme::system_is_dark(), dpi: taskbar_dpi() }
    }

    fn menu_icon_size(self) -> i32 {
        (MENU_ICON * self.dpi.max(96)).div_ceil(96) as i32
    }
}

/// The taskbar's DPI: the notification area, and the menu, are on it.
fn taskbar_dpi() -> u32 {
    let dpi = match unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) } {
        Ok(taskbar) => unsafe { GetDpiForWindow(taskbar) },
        Err(_) => 0,
    };
    if dpi > 0 {
        dpi
    } else {
        unsafe { GetDpiForSystem() }
    }
}

/// Draws the menu's icons: a glyph of the icon font in a 32-bit DIB with
/// premultiplied alpha, which menus draw with its transparency.
struct Painter {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    font: String,
}

impl Painter {
    fn new() -> WinResult<Self> {
        let d2d: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let font = crate::osd::first_font(&dwrite, &crate::osd::ICON_FONTS);
        info!("tray menu: icons in {font}");
        Ok(Self { d2d, dwrite, font })
    }

    fn glyph(&self, glyph: char, size: i32, color: Rgba) -> WinResult<HBITMAP> {
        let dc = unsafe { CreateCompatibleDC(None) };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: size, // bottom-up, as menus expect
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = match unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) } {
            Ok(bitmap) => bitmap,
            Err(e) => {
                let _ = unsafe { DeleteDC(dc) };
                return Err(e);
            }
        };
        let previous = unsafe { SelectObject(dc, bitmap.into()) };
        let drawn = self.draw(dc, glyph, size, color);
        unsafe {
            SelectObject(dc, previous);
            let _ = DeleteDC(dc);
        }
        match drawn {
            Ok(()) => Ok(bitmap),
            Err(e) => {
                let _ = unsafe { DeleteObject(bitmap.into()) };
                Err(e)
            }
        }
    }

    fn draw(&self, dc: windows::Win32::Graphics::Gdi::HDC, glyph: char, size: i32, color: Rgba) -> WinResult<()> {
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let target = unsafe { self.d2d.CreateDCRenderTarget(&properties)? };
        unsafe { target.BindDC(dc, &RECT { left: 0, top: 0, right: size, bottom: size })? };
        let format = unsafe {
            self.dwrite.CreateTextFormat(
                &HSTRING::from(self.font.as_str()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size as f32,
                w!(""),
            )?
        };
        unsafe {
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        }
        let mut text = [0u16; 2];
        let text = glyph.encode_utf16(&mut text);
        let bounds = D2D_RECT_F { left: 0.0, top: 0.0, right: size as f32, bottom: size as f32 };
        unsafe {
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F::default()));
            let brush = target.CreateSolidColorBrush(&color.d2d(), None)?;
            target.DrawText(text, &format, &bounds, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            target.EndDraw(None, None)
        }
    }
}

struct Tray {
    icon: TrayIcon<Wry>,
    menu: Menu<Wry>,
    /// The menu `tray-icon` opens.
    hmenu: isize,
    error: MenuItem<Wry>,
    track: MenuItem<Wry>,
    player: MenuItem<Wry>,
    mute: CheckMenuItem<Wry>,
    previous: MenuItem<Wry>,
    play_pause: MenuItem<Wry>,
    next: MenuItem<Wry>,
    shuffle: CheckMenuItem<Wry>,
    repeat: CheckMenuItem<Wry>,
    updates: MenuItem<Wry>,
    error_shown: bool,
    track_shown: bool,
    shown: Option<MenuSpec>,
    /// The shortcuts of the commands ([`COMMANDS`]), and as they are
    /// written: again at each opening, the keyboard layout may have changed.
    shortcuts: [Option<Shortcut>; 6],
    shortcut_texts: [Option<String>; 6],
    look: Look,
    painter: Option<Painter>,
    /// The menu's icons for [`Self::look`], made on demand.
    bitmaps: HashMap<(char, Ink), HBITMAP>,
    /// The tray image shown, and the look it was made for.
    shown_icon: Option<(IconChoice, Look)>,
    /// The decoded strip for the icon's size.
    strip: Option<(u32, Vec<u8>)>,
}

static APP: OnceLock<AppHandle> = OnceLock::new();

thread_local! {
    /// Never dropped, like the OSD (`osd/windows.rs`, C11): the menu painter's
    /// Direct2D factory must not be released while the process exits.
    static TRAY: ManuallyDrop<RefCell<Option<Tray>>> = const { ManuallyDrop::new(RefCell::new(None)) };
    /// What came before [`install`]: applied by it.
    static PENDING: RefCell<(Option<(MenuSpec, IconChoice)>, Option<Vec<(Action, Shortcut)>>)> =
        const { RefCell::new((None, None)) };
}

/// Runs `change` on the tray, if it is there and not busy (a message
/// dispatched while it changes).
fn with_tray(change: impl FnOnce(&mut Tray)) -> bool {
    TRAY.with(|t| match t.try_borrow_mut() {
        Ok(mut tray) => {
            if let Some(tray) = tray.as_mut() {
                change(tray);
            }
            true
        }
        Err(_) => false,
    })
}

/// The menu's commands that have a shortcut, in the order of
/// [`Tray::shortcuts`].
const COMMANDS: [Action; 6] =
    [Action::PrevTrack, Action::PlayPause, Action::NextTrack, Action::Mute, Action::Shuffle, Action::Repeat];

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
    let updates = item("updates", Text::Updates.get(), true)?;
    let quit = item("quit", Text::Quit.get(), true)?;
    // In the order of `lines::FIXED`, which `lines::position` counts in.
    let separators = lines::FIXED
        .iter()
        .filter(|entry| entry.is_none())
        .map(|_| PredefinedMenuItem::separator(app))
        .collect::<tauri::Result<Vec<_>>>()?;
    let mut separator = separators.iter();
    let entries: Vec<&dyn IsMenuItem<Wry>> = lines::FIXED
        .iter()
        .map(|entry| -> &dyn IsMenuItem<Wry> {
            match entry {
                None => separator.next().expect("one separator for each None"),
                Some(Line::Player) => &player,
                Some(Line::Mute) => &mute,
                Some(Line::Previous) => &previous,
                Some(Line::PlayPause) => &play_pause,
                Some(Line::Next) => &next,
                Some(Line::Shuffle) => &shuffle,
                Some(Line::Repeat) => &repeat,
                Some(Line::Settings) => &settings,
                Some(Line::Updates) => &updates,
                Some(Line::Quit) => &quit,
                Some(Line::Error | Line::Track) => unreachable!("inserted above the others"),
            }
        })
        .collect();
    let menu = Menu::with_items(app, &entries)?;
    tray.set_menu(Some(menu.clone()))?;
    let hmenu = menu.hpopupmenu()?;
    let _ = APP.set(app.clone());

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
                with_tray(Tray::restore_checks);
                match event.id().as_ref() {
                    "mute" => TrayEvent::Command(Action::Mute),
                    "shuffle" => TrayEvent::Command(Action::Shuffle),
                    _ => TrayEvent::Command(Action::Repeat),
                }
            }
            "settings" => TrayEvent::Settings,
            "updates" => TrayEvent::Updates,
            "quit" => TrayEvent::Quit,
            _ => return,
        };
        send_menu(event);
    });
    app.on_tray_icon_event(move |_app, event| {
        if let TrayIconEvent::Click { button: MouseButton::Left | MouseButton::Right, button_state: MouseButtonState::Down, .. } =
            event
        {
            refresh_before_opening(&send);
        }
    });

    let look = Look::now();
    win_theme::set_menus_dark(look.dark);
    let painter = Painter::new().map_err(|e| warn!("tray menu: no icons: {e}")).ok();
    TRAY.with(|t| {
        *t.borrow_mut() = Some(Tray {
            icon: tray.clone(),
            menu,
            hmenu,
            error,
            track,
            player,
            mute,
            previous,
            play_pause,
            next,
            shuffle,
            repeat,
            updates: updates.clone(),
            error_shown: false,
            track_shown: false,
            shown: None,
            shortcuts: [None; 6],
            shortcut_texts: Default::default(),
            look,
            painter,
            bitmaps: HashMap::new(),
            shown_icon: None,
            strip: None,
        })
    });
    follow_theme();
    let (pending, shortcuts) = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    if let Some(shortcuts) = shortcuts {
        set_shortcuts(shortcuts);
    }
    let (spec, icon) = pending.unwrap_or_else(|| (super::menu_spec(&super::TrayView::default()), IconChoice { step: None, warning: false }));
    apply(spec, icon);
    info!("tray: menu installed, {} px icons ({} dpi), {} mode", look.menu_icon_size(), look.dpi, if look.dark { "dark" } else { "light" });
    Ok(())
}

/// Asks for a refresh and waits for it (at most [`super::MENU_WAIT`]), so
/// that the menu opens with the current state instead of changing under the
/// eyes (seen on macOS in D2). On the button's press: `tray-icon` opens the
/// menu at its release, once this returns.
fn refresh_before_opening(send: &impl Fn(TrayEvent)) {
    with_tray(|tray| {
        tray.look_again();
        tray.write_shortcuts();
    });
    let since = super::refresh_count();
    let started = Instant::now();
    send(TrayEvent::Opened);
    let fresh = super::wait_for_refresh(since, super::MENU_WAIT);
    super::apply_latest();
    let waited = started.elapsed().as_millis();
    if fresh {
        debug!("tray menu: opens after its refresh ({waited} ms)");
    } else {
        debug!("tray menu: opens with the last state known, refresh still running after {waited} ms");
    }
}

/// Shows `spec` and `icon`. On the main thread.
pub fn apply(spec: MenuSpec, icon: IconChoice) {
    let applied = TRAY.with(|t| match t.try_borrow_mut() {
        Ok(mut tray) => match tray.as_mut() {
            Some(tray) => {
                tray.apply(spec.clone(), icon);
                true
            }
            None => {
                PENDING.with(|p| p.borrow_mut().0 = Some((spec.clone(), icon)));
                true
            }
        },
        Err(_) => false,
    });
    if !applied {
        // Busy (a message dispatched while the tray changes): again later.
        if let Some(app) = APP.get() {
            let _ = app.run_on_main_thread(super::apply_latest);
        }
    }
}

/// Writes the shortcuts after their commands. On the main thread.
pub fn set_shortcuts(shortcuts: Vec<(Action, Shortcut)>) {
    let installed = TRAY.with(|t| t.borrow().is_some());
    if !installed {
        PENDING.with(|p| p.borrow_mut().1 = Some(shortcuts));
        return;
    }
    with_tray(|tray| {
        for (index, action) in COMMANDS.into_iter().enumerate() {
            tray.shortcuts[index] = shortcuts.iter().find(|(a, _)| *a == action).map(|(_, s)| *s);
        }
        tray.write_shortcuts();
    });
}

/// Dev tool (`--tray-remote locate`): writes `icon X Y W H`, in physical
/// pixels of the virtual screen. On the main thread.
pub fn locate_icon(app: &AppHandle, report: std::path::PathBuf) {
    let rect = app.tray_by_id("main").and_then(|tray| tray.rect().ok().flatten());
    match rect {
        Some(rect) => {
            let position = rect.position.to_physical::<i32>(1.0);
            let size = rect.size.to_physical::<u32>(1.0);
            let line = format!("icon {} {} {} {}\n", position.x, position.y, size.width, size.height);
            if let Err(e) = std::fs::write(&report, line) {
                warn!("tray remote: cannot write {}: {e}", report.display());
            }
        }
        None => warn!("tray remote: the icon's place is unknown"),
    }
}

impl Tray {
    fn apply(&mut self, spec: MenuSpec, icon: IconChoice) {
        self.look_again();
        if self.shown.as_ref() != Some(&spec) {
            if let Err(e) = self.apply_menu(&spec) {
                warn!("cannot update the tray menu: {e}");
            }
            self.set_images(&spec);
            self.shown = Some(spec);
        }
        self.apply_icon(icon);
    }

    fn apply_menu(&mut self, spec: &MenuSpec) -> tauri::Result<()> {
        // The error line first, then the title.
        match &spec.error {
            Some(error) => {
                self.error.set_text(lines::menu_text(error))?;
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
                self.track.set_text(lines::menu_text(&line))?;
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
        self.player.set_text(lines::menu_text(&spec.player))?;
        self.previous.set_enabled(spec.previous_enabled)?;
        self.next.set_enabled(spec.next_enabled)?;
        self.play_pause.set_enabled(spec.play_pause_enabled)?;
        self.mute.set_enabled(spec.mute_enabled)?;
        self.shuffle.set_enabled(spec.shuffle_enabled)?;
        self.repeat.set_enabled(spec.repeat_enabled)?;
        self.updates.set_text(spec.updates.title())?;
        self.updates.set_enabled(spec.updates.enabled())?;
        self.set_checks(spec)?;
        self.write_commands(spec)
    }

    /// « Son coupé », « Lecture aléatoire » and « Répétition » as `spec`
    /// has them.
    fn set_checks(&self, spec: &MenuSpec) -> tauri::Result<()> {
        self.mute.set_checked(spec.muted)?;
        self.shuffle.set_checked(spec.shuffle)?;
        self.repeat.set_checked(spec.repeat)
    }

    /// Sets the check lines back to the state shown, after a click.
    fn restore_checks(&mut self) {
        if let Some(spec) = &self.shown {
            if let Err(e) = self.set_checks(spec) {
                warn!("tray menu: cannot set a check line: {e}");
            }
        }
    }

    /// The commands ([`COMMANDS`]), with their shortcuts.
    fn write_commands(&self, spec: &MenuSpec) -> tauri::Result<()> {
        let play_pause = match spec.play_pause {
            PlayPauseLine::Play => Text::Play.get(),
            PlayPauseLine::Pause => Text::Pause.get(),
        };
        let text = |index: usize, name: &str| lines::with_shortcut(name, self.shortcut_texts[index].as_deref());
        self.previous.set_text(text(0, Text::Previous.get()))?;
        self.play_pause.set_text(text(1, play_pause))?;
        self.next.set_text(text(2, Text::Next.get()))?;
        self.mute.set_text(text(3, Text::MenuMute.get()))?;
        self.shuffle.set_text(text(4, Text::Shuffle.get()))?;
        self.repeat.set_text(text(5, Text::Repeat.get()))
    }

    /// Writes the shortcuts as the keyboard layout names them now, if that
    /// changed what the menu shows.
    fn write_shortcuts(&mut self) {
        let texts = self.shortcuts.map(|shortcut| shortcut.map(|s| shortcut_text(&s)));
        if texts == self.shortcut_texts {
            return;
        }
        self.shortcut_texts = texts;
        if let Some(spec) = &self.shown {
            if let Err(e) = self.write_commands(spec) {
                warn!("tray menu: cannot show the shortcuts: {e}");
            }
        }
    }

    /// Puts each line's icon on it, for `spec` (shown or about to be).
    fn set_images(&mut self, spec: &MenuSpec) {
        let error = lines::shown(Line::Error, spec);
        let track = lines::shown(Line::Track, spec);
        for line in LINES {
            if !lines::shown(line, spec) {
                continue;
            }
            let Some((glyph, ink)) = lines::icon(line, spec) else { continue };
            let Some(bitmap) = self.bitmap(glyph, ink) else { continue };
            let info = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP,
                hbmpItem: bitmap,
                ..Default::default()
            };
            let position = lines::position(line, error, track);
            if let Err(e) = unsafe { SetMenuItemInfoW(HMENU(self.hmenu as *mut _), position, true, &info) } {
                warn!("tray menu: cannot put the icon of {line:?} (position {position}): {e}");
            }
        }
    }

    fn bitmap(&mut self, glyph: char, ink: Ink) -> Option<HBITMAP> {
        if let Some(bitmap) = self.bitmaps.get(&(glyph, ink)) {
            return Some(*bitmap);
        }
        let painter = self.painter.as_ref()?;
        match painter.glyph(glyph, self.look.menu_icon_size(), ink_color(ink, self.look.dark)) {
            Ok(bitmap) => {
                self.bitmaps.insert((glyph, ink), bitmap);
                Some(bitmap)
            }
            Err(e) => {
                warn!("tray menu: cannot draw the icon U+{:04X}: {e}", glyph as u32);
                None
            }
        }
    }

    /// Reads the Windows mode and the taskbar's scale again; on a change,
    /// the menu, its icons and the tray image follow.
    fn look_again(&mut self) {
        let look = Look::now();
        if look == self.look {
            return;
        }
        info!("tray: Windows mode {}, taskbar at {} dpi", if look.dark { "dark" } else { "light" }, look.dpi);
        if look.dark != self.look.dark {
            win_theme::set_menus_dark(look.dark);
        }
        self.look = look;
        let old = std::mem::take(&mut self.bitmaps);
        if let Some(spec) = self.shown.clone() {
            self.set_images(&spec);
        }
        // The menu holds the new images: the old ones can go.
        for bitmap in old.into_values() {
            let _ = unsafe { DeleteObject(bitmap.into()) };
        }
        if let Some((icon, _)) = self.shown_icon {
            self.apply_icon(icon);
        }
    }

    fn apply_icon(&mut self, icon: IconChoice) {
        if self.shown_icon == Some((icon, self.look)) {
            return;
        }
        let size = windows_icon::size_for(self.look.dpi);
        if self.strip.as_ref().is_none_or(|(s, _)| *s != size) {
            let index = windows_icon::SIZES.iter().position(|&s| s == size).unwrap_or(0);
            match Image::from_bytes(windows_icon::STRIPS[index]) {
                Ok(image) => self.strip = Some((size, image.rgba().to_vec())),
                Err(e) => {
                    warn!("tray icon: cannot read the {size} px images: {e}");
                    return;
                }
            }
        }
        let Some((_, strip)) = self.strip.as_ref() else { return };
        let (glyph, warning) =
            if self.look.dark { (windows_icon::WHITE, ORANGE_ON_DARK) } else { (windows_icon::BLACK, ORANGE_ON_LIGHT) };
        let pixels = windows_icon::image(strip, size, icon, glyph, warning);
        match self.icon.set_icon(Some(Image::new_owned(pixels, size, size))) {
            Ok(()) => {
                self.shown_icon = Some((icon, self.look));
                debug!(
                    "tray icon: {}{}, {size} px",
                    icon.step.map_or("no volume".into(), |s| format!("{} %", u16::from(s) * 10)),
                    if icon.warning { ", warning" } else { "" }
                );
            }
            Err(e) => warn!("tray icon: cannot change it: {e}"),
        }
    }
}

/// A hidden window gets the broadcasts of a theme or display change.
fn follow_theme() {
    let created = (|| -> WinResult<HWND> {
        let instance = unsafe { GetModuleHandleW(None)? };
        let class_name = w!("TINYDIAL_TRAY");
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe { RegisterClassExW(&class) };
        // A top-level window, never shown: message-only windows do not get
        // broadcasts.
        unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("Tinydial tray"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
    })();
    if let Err(e) = created {
        warn!("tray: cannot follow the Windows mode: {e}");
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if matches!(message, WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE) {
        for (id, delay) in LOOK_LATER {
            unsafe { SetTimer(Some(hwnd), id, delay, None) };
        }
    }
    let changed = match message {
        // Sent when the Windows mode (or the accent) changes.
        WM_SETTINGCHANGE if lparam.0 != 0 => {
            let area = unsafe { PCWSTR(lparam.0 as *const u16).to_string() }.unwrap_or_default();
            area == "ImmersiveColorSet"
        }
        WM_TIMER if LOOK_LATER.iter().any(|&(id, _)| id == wparam.0) => {
            let _ = unsafe { KillTimer(Some(hwnd), wparam.0) };
            true
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_LOOK_AGAIN => true,
        _ => false,
    };
    if changed && !with_tray(Tray::look_again) {
        // Busy (a broadcast dispatched while the tray changes): later.
        let _ = unsafe { PostMessageW(Some(hwnd), WM_LOOK_AGAIN, WPARAM(0), LPARAM(0)) };
    }
    if message == WM_LOOK_AGAIN || (message == WM_TIMER && changed) {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

impl Drop for Tray {
    fn drop(&mut self) {
        for bitmap in self.bitmaps.values() {
            let _ = unsafe { DeleteObject((*bitmap).into()) };
        }
    }
}
