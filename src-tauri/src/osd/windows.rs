//! Windows OSD (SPEC §5, W-1): a layered, click-through, non-activating,
//! topmost tool window at the bottom centre of the screen that holds the
//! mouse, 12 px above the taskbar. Fluent style of the validated mock-ups
//! (D1): 8 px corners, a nearly opaque background, Segoe UI Variable and
//! Segoe Fluent Icons, Windows' accent colour, light or dark like the
//! taskbar, a drop shadow; with « High contrast », the system's colours.
//!
//! The window is drawn pixel by pixel: Direct2D and DirectWrite render the
//! bubble and its shadow into a bitmap at the screen's DPI, and
//! `UpdateLayeredWindow` puts it on screen with its alpha. What moves (the
//! fade, the 4 px rise at entry, the volume bar, the scroll) is stepped by
//! a timer on the main thread, only while it runs, and computed from the
//! time elapsed: a late timer drops a frame, it never slows anything down.
//!
//! Layout, scroll and fades come from `layout` with [`WINDOWS`] metrics,
//! in pixels at 100 %, like the macOS bubble with its own.
//!
//! Not tested on a PC yet: written on a Mac, compiled for Windows (see
//! `.claude/windows-test-brief.md`).

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tracing::{debug, info, warn};
use windows::core::{w, Interface, Result as WinResult, BOOL, HSTRING, PCWSTR};
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Foundation::{COLORREF, D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Brush, ID2D1DCRenderTarget, ID2D1SolidColorBrush, ID2D1Factory, ID2D1Layer, ID2D1RenderTarget,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_GAMMA_2_2, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_WORD,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DeleteDC, DeleteObject, GetMonitorInfoW, GetSysColor,
    MonitorFromPoint, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, DIB_RGB_COLORS, HBITMAP, HBRUSH, HDC, HGDIOBJ,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY, SYS_COLOR_INDEX,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, KillTimer, RegisterClassExW, SetLayeredWindowAttributes,
    SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, UpdateLayeredWindow, HTTRANSPARENT, HWND_TOPMOST,
    LWA_ALPHA, MA_NOACTIVATE, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ULW_ALPHA, WM_DPICHANGED,
    WM_MOUSEACTIVATE, WM_NCHITTEST, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_numerics::{Matrix3x2, Vector2};

use super::layout::{self, EdgeOpacity, Frame, Kind, Layout, LineScroll, ScreenRect, ScrollPlan, WINDOWS};
use super::shadow::{self, ShadowSpec};
use super::{is_current, OsdContent, OsdIcon, Style, ENTRY_SECS, EXIT_SECS, REDUCED_ENTRY_SECS};

const CLASS_NAME: PCWSTR = w!("TINYDIAL_OSD");
const TIMER_ID: usize = 1;
/// The shortest timer: Windows rounds it up to its tick (~15.6 ms, 64 Hz).
const FRAME_MS: u32 = 10;
/// The bubble rises this far as it appears, with a slight bounce: from the
/// taskbar, where the macOS bubble drops from the menu bar.
const ENTRY_RISE: f64 = 4.0;
/// About one key-repeat interval, so a held volume key moves the bar continuously.
const BAR_ANIMATION_SECS: f64 = 0.1;
/// Room above and below a line for accents and descenders (fades are horizontal).
const CLIP_SLACK: f64 = 3.0;
/// No wrapping: the line's own width is measured.
const UNBOUNDED: f32 = 100_000.0;
/// Segoe UI Variable on Windows 11, Segoe UI on Windows 10.
const TEXT_FONTS: [&str; 2] = ["Segoe UI Variable Text", "Segoe UI"];
/// Segoe Fluent Icons on Windows 11, Segoe MDL2 Assets on Windows 10 (same code points).
pub(crate) const ICON_FONTS: [&str; 2] = ["Segoe Fluent Icons", "Segoe MDL2 Assets"];
/// Title, message, error.
const FONT_SIZE: f32 = 14.0;
/// Artist, player's name.
const SMALL_FONT_SIZE: f32 = 12.0;
const PERCENT_FONT_SIZE: f32 = 13.0;
const ICON_SIZE: f32 = 16.0;
/// `Volume0` to `Volume3`: the speaker stays put, the waves appear one by one.
const VOLUME_GLYPHS: [char; 4] = ['\u{E992}', '\u{E993}', '\u{E994}', '\u{E995}'];
const WARNING_GLYPH: char = '\u{E7BA}';
/// Forces the light or dark bubble (`light`, `dark`), to look at both.
const THEME_ENV: &str = "TINYDIAL_OSD_THEME";

thread_local! {
    // Win32 windows belong to their thread: the bubble lives on the main thread.
    //
    // Never dropped: the main thread's locals are only destroyed while the process
    // exits (`std::process::exit`, e.g. from tao on `WM_ENDSESSION`), after Windows
    // has killed the other threads. Releasing the Direct2D factory then makes WARP
    // flush on its dead thread pool, which raises 0xC000000D and shows an
    // "Application Error" box (C11). The system frees everything at exit anyway.
    static OSD: ManuallyDrop<RefCell<Option<Osd>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// Logged once if the bubble cannot be created.
static FAILED: AtomicBool = AtomicBool::new(false);

/// Shows `content`; returns how many seconds its scroll still needs.
pub fn show(content: &OsdContent, style: &Style) -> f64 {
    OSD.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            match Osd::new() {
                Ok(osd) => *slot = Some(osd),
                Err(e) => {
                    if !FAILED.swap(true, Ordering::Relaxed) {
                        warn!("osd: cannot create the bubble: {e}");
                    }
                    return 0.0;
                }
            }
        }
        let osd = slot.as_mut().expect("just created");
        match osd.update(content, style) {
            Ok(remaining) => remaining,
            Err(e) => {
                warn!("osd: cannot draw the bubble: {e}");
                0.0
            }
        }
    })
}

/// Fades the bubble out, unless a show for a later `generation` comes first.
pub fn hide(generation: u64) {
    OSD.with(|cell| {
        if let Some(osd) = cell.borrow_mut().as_mut() {
            osd.fade_out(generation);
        }
    });
}

/// A colour with straight alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgba {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl Rgba {
    const fn new(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
    }

    /// A `GetSysColor` value (`0x00BBGGRR`), opaque.
    fn system(index: SYS_COLOR_INDEX) -> Self {
        let bgr = unsafe { GetSysColor(index) };
        Self::new((bgr & 0xFF) as u8, ((bgr >> 8) & 0xFF) as u8, ((bgr >> 16) & 0xFF) as u8, 1.0)
    }

    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.r, g: self.g, b: self.b, a: self.a }
    }
}

/// The bubble's colours, read again at each show.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Theme {
    background: Rgba,
    primary: Rgba,
    secondary: Rgba,
    track: Rgba,
    accent: Rgba,
    warning: Rgba,
    /// 1 px around the bubble.
    border: Rgba,
    /// 1 px inside its edge (dark only).
    inner_border: Option<Rgba>,
    shadow: ShadowSpec,
}

impl Theme {
    /// The mock-ups' light Fluent bubble; `accent` is the accent's Dark 1
    /// shade, as Fluent uses on a light surface.
    fn light(accent: Option<Rgba>) -> Self {
        Self {
            background: Rgba::new(249, 249, 249, 0.96),
            primary: Rgba::new(0, 0, 0, 0.85),
            secondary: Rgba::new(0, 0, 0, 0.50),
            track: Rgba::new(0, 0, 0, 0.12),
            accent: accent.unwrap_or(Rgba::new(0x00, 0x5F, 0xB8, 1.0)),
            warning: Rgba::new(0xFF, 0x95, 0x00, 1.0),
            border: Rgba::new(0, 0, 0, 0.06),
            inner_border: None,
            shadow: shadow::BUBBLE,
        }
    }

    /// The dark one; `accent` is the accent's Light 2 shade.
    fn dark(accent: Option<Rgba>) -> Self {
        Self {
            background: Rgba::new(44, 44, 44, 0.97),
            primary: Rgba::new(255, 255, 255, 0.92),
            secondary: Rgba::new(255, 255, 255, 0.58),
            track: Rgba::new(255, 255, 255, 0.20),
            accent: accent.unwrap_or(Rgba::new(0x60, 0xCD, 0xFF, 1.0)),
            warning: Rgba::new(0xFF, 0x9F, 0x0A, 1.0),
            border: Rgba::new(0, 0, 0, 0.35),
            inner_border: Some(Rgba::new(255, 255, 255, 0.07)),
            shadow: ShadowSpec { opacity: 0.30, ..shadow::BUBBLE },
        }
    }

    /// « High contrast »: the system's colours, opaque, outlined, no shadow.
    fn high_contrast() -> Self {
        let text = Rgba::system(COLOR_WINDOWTEXT);
        Self {
            background: Rgba::system(COLOR_WINDOW),
            primary: text,
            secondary: text,
            track: Rgba::system(COLOR_GRAYTEXT),
            accent: Rgba::system(COLOR_HIGHLIGHT),
            warning: text,
            border: text,
            inner_border: None,
            shadow: ShadowSpec { opacity: 0.0, ..shadow::BUBBLE },
        }
    }
}

/// Where the bubble goes on screen, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    /// The screen's scale: 1.0 at 100 %, 1.5 at 150 %…
    scale: f64,
    /// The window's top-left corner at rest, and its size: the bubble and
    /// the room for its shadow.
    window: (i32, i32),
    size: (i32, i32),
    /// The bubble's top-left corner in the window, and its size.
    inset: (i32, i32),
    bubble: (i32, i32),
}

impl Placement {
    /// At the bottom centre of the screen that holds the mouse, above the
    /// taskbar ([`layout::windows_origin`]), at that screen's DPI.
    fn current(width: f64, height: f64, shadow: &ShadowSpec) -> Self {
        let (work, scale) = bubble_screen();
        let px = |v: f64| (v * scale).round() as i32;
        let bubble = (px(width), px(height));
        let (x, y) = layout::windows_origin(work, bubble.0, bubble.1, px(layout::WINDOWS_BOTTOM_MARGIN));
        let (side, top, bottom) = shadow::margins(shadow, scale);
        Self {
            scale,
            window: (x - side, y - top),
            size: (bubble.0 + 2 * side, bubble.1 + top + bottom),
            inset: (side, top),
            bubble,
        }
    }
}

/// The work area (the screen without the taskbar) of the primary screen, and
/// its scale: Windows 11 shows its own volume bubble there, whatever the
/// mouse and the active window (seen in C, SPEC §5, D6). The primary screen
/// holds (0, 0).
pub(super) fn bubble_screen() -> (ScreenRect, f64) {
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let work = if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        info.rcWork
    } else {
        RECT { left: 0, top: 0, right: 1920, bottom: 1032 }
    };
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    let scale = match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } {
        Ok(()) if dpi_x > 0 => f64::from(dpi_x) / 96.0,
        _ => 1.0,
    };
    (ScreenRect { left: work.left, top: work.top, right: work.right, bottom: work.bottom }, scale)
}

/// A memory DC with a 32-bit top-down DIB, the window's pixels.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    size: (i32, i32),
}

impl Surface {
    fn new(size: (i32, i32)) -> WinResult<Self> {
        let dc = unsafe { CreateCompatibleDC(None) };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0,
                biHeight: -size.1, // top-down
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
        Ok(Self { dc, bitmap, previous, size })
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The text formats, made once with the fonts found.
struct Formats {
    title: IDWriteTextFormat,
    artist: IDWriteTextFormat,
    name: IDWriteTextFormat,
    percent: IDWriteTextFormat,
    error: IDWriteTextFormat,
    icon: IDWriteTextFormat,
}

impl Formats {
    fn new(dwrite: &IDWriteFactory) -> WinResult<Self> {
        let text = first_font(dwrite, &TEXT_FONTS);
        let icons = first_font(dwrite, &ICON_FONTS);
        info!("osd: fonts {text} and {icons}");
        let line = |weight, size| -> WinResult<IDWriteTextFormat> {
            let format = text_format(dwrite, &text, weight, size)?;
            unsafe {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            }
            Ok(format)
        };
        let percent = line(DWRITE_FONT_WEIGHT_MEDIUM, PERCENT_FONT_SIZE)?;
        unsafe { percent.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)? };
        let error = error_format(dwrite, &text)?;
        let icon = text_format(dwrite, &icons, DWRITE_FONT_WEIGHT_NORMAL, ICON_SIZE)?;
        unsafe {
            icon.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            icon.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        Ok(Self {
            title: line(DWRITE_FONT_WEIGHT_SEMI_BOLD, FONT_SIZE)?,
            artist: line(DWRITE_FONT_WEIGHT_NORMAL, SMALL_FONT_SIZE)?,
            name: line(DWRITE_FONT_WEIGHT_MEDIUM, SMALL_FONT_SIZE)?,
            percent,
            error,
            icon,
        })
    }

    /// Font of line `index` in a bubble of `kind`, and whether it is grey.
    fn line(&self, kind: Kind, index: usize) -> (&IDWriteTextFormat, bool) {
        match (kind, index) {
            (Kind::VolumeWithPlayer, _) => (&self.name, true),
            (_, 0) => (&self.title, false),
            _ => (&self.artist, true),
        }
    }
}

/// The first of `names` installed, else the last one (DirectWrite falls
/// back by itself).
pub(crate) fn first_font(dwrite: &IDWriteFactory, names: &[&str]) -> String {
    let mut collection: Option<IDWriteFontCollection> = None;
    if unsafe { dwrite.GetSystemFontCollection(&mut collection, false) }.is_ok() {
        if let Some(collection) = collection {
            for name in names {
                let (mut index, mut exists) = (0u32, BOOL(0));
                let found = unsafe { collection.FindFamilyName(&HSTRING::from(*name), &mut index, &mut exists) };
                if found.is_ok() && exists.as_bool() {
                    return (*name).to_owned();
                }
            }
        }
    }
    names.last().copied().unwrap_or("Segoe UI").to_owned()
}

fn text_format(dwrite: &IDWriteFactory, family: &str, weight: DWRITE_FONT_WEIGHT, size: f32) -> WinResult<IDWriteTextFormat> {
    unsafe {
        dwrite.CreateTextFormat(
            &HSTRING::from(family),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!(""),
        )
    }
}

/// Errors wrap, and are cut with « … » past their last line.
fn error_format(dwrite: &IDWriteFactory, family: &str) -> WinResult<IDWriteTextFormat> {
    let format = text_format(dwrite, family, DWRITE_FONT_WEIGHT_SEMI_BOLD, FONT_SIZE)?;
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let sign = dwrite.CreateEllipsisTrimmingSign(&format)?;
        let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_WORD, delimiter: 0, delimiterCount: 0 };
        format.SetTrimming(&trimming, &sign)?;
    }
    Ok(format)
}

fn text_layout(dwrite: &IDWriteFactory, text: &str, format: &IDWriteTextFormat, width: f32, height: f32) -> WinResult<IDWriteTextLayout> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe { dwrite.CreateTextLayout(&wide, format, width, height) }
}

fn metrics(layout: &IDWriteTextLayout) -> DWRITE_TEXT_METRICS {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    let _ = unsafe { layout.GetMetrics(&mut metrics) };
    metrics
}

/// How many lines `text` takes in the error's font, `width` pixels wide
/// (at 100 %).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn wrapped_lines(text: &str, width: f64) -> usize {
    let lines = || -> WinResult<usize> {
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let format = error_format(&dwrite, &first_font(&dwrite, &TEXT_FONTS))?;
        Ok(error_lines(&dwrite, &format, text, width)?.1)
    };
    lines().unwrap_or(1)
}

/// The error's layout at `width`, and its number of lines.
fn error_lines(dwrite: &IDWriteFactory, format: &IDWriteTextFormat, text: &str, width: f64) -> WinResult<(IDWriteTextLayout, usize)> {
    let layout = text_layout(dwrite, text, format, width as f32, UNBOUNDED)?;
    let lines = metrics(&layout).lineCount.max(1) as usize;
    Ok((layout, lines))
}

/// One line of text that scrolls when it overflows.
struct TextLine {
    layout: IDWriteTextLayout,
    frame: Frame,
    /// Text width minus frame width, in pixels at 100 %.
    overflow: f64,
    secondary: bool,
    /// Its part of the scroll plan, if it overflows.
    scroll: Option<LineScroll>,
}

/// What the bubble shows, laid out.
struct Scene {
    kind: Kind,
    texts: Vec<String>,
    layout: Layout,
    theme: Theme,
    icon: IDWriteTextLayout,
    warning: bool,
    lines: Vec<TextLine>,
    percent: Option<IDWriteTextLayout>,
    error: Option<(IDWriteTextLayout, f64)>,
    plan: Option<ScrollPlan>,
}

/// A change of the window's alpha in progress: a show during a fade-out
/// turns it around from the current alpha, and the window is only hidden
/// once fully faded.
struct Fade {
    from: f64,
    to: f64,
    started: Instant,
    seconds: f64,
    /// The entry's rise: the window starts this low under its place.
    rise: f64,
    /// For a fade-out: the show it ends.
    hides: Option<u64>,
}

/// The volume bar's fill, as a fraction, moving to a new value.
#[derive(Clone, Copy)]
struct Bar {
    from: f64,
    to: f64,
    started: Option<Instant>,
}

impl Bar {
    fn at(&self, now: Instant) -> f64 {
        match self.started {
            Some(started) => {
                let t = (now.duration_since(started).as_secs_f64() / BAR_ANIMATION_SECS).min(1.0);
                self.from + (self.to - self.from) * t
            }
            None => self.to,
        }
    }
}

/// Key of the cached shadow bitmap.
#[derive(Clone, Copy, PartialEq)]
struct ShadowKey {
    size: (i32, i32),
    inset: (i32, i32),
    bubble: (i32, i32),
    radius_px: i32,
    opacity_pct: i32,
}

struct Osd {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    formats: Formats,
    /// Windows' accent colour (WinRT), if available.
    ui: Option<UISettings>,
    target: Option<ID2D1DCRenderTarget>,
    surface: Option<Surface>,
    shadow: Option<(ShadowKey, ID2D1Bitmap)>,
    scene: Option<Scene>,
    placement: Option<Placement>,
    visible: bool,
    alpha: f64,
    /// Pixels (at 100 %) under the place of rest, during the entry.
    rise: f64,
    fade: Option<Fade>,
    bar: Bar,
    /// When the current scroll plan started.
    scroll: Option<Instant>,
    /// The scroll's last position is on screen: nothing moves any more.
    scroll_ended: bool,
    timer: bool,
    /// The pixels must be drawn again before the next frame goes on screen.
    dirty: bool,
    /// `--osd-remote`: forced light (`Some(false)`) or dark (`Some(true)`).
    dark_override: Option<bool>,
}

impl Osd {
    fn new() -> WinResult<Self> {
        let d2d: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let formats = Formats::new(&dwrite)?;
        let hwnd = create_window()?;
        let ui = match UISettings::new() {
            Ok(ui) => Some(ui),
            Err(e) => {
                debug!("osd: no UISettings, default accent: {e}");
                None
            }
        };
        let dark_override = match std::env::var(THEME_ENV).as_deref() {
            Ok("dark") => Some(true),
            Ok("light") => Some(false),
            _ => None,
        };
        info!("osd: layered window created");
        Ok(Self {
            hwnd,
            d2d,
            dwrite,
            formats,
            ui,
            target: None,
            surface: None,
            shadow: None,
            scene: None,
            placement: None,
            visible: false,
            alpha: 0.0,
            rise: 0.0,
            fade: None,
            bar: Bar { from: 0.0, to: 0.0, started: None },
            scroll: None,
            scroll_ended: true,
            timer: false,
            dirty: true,
            dark_override,
        })
    }

    fn update(&mut self, content: &OsdContent, style: &Style) -> WinResult<f64> {
        let now = Instant::now();
        let (kind, texts) = self.texts(content, style);
        let layout = layout::layout(&WINDOWS, kind, style.width);
        // A new volume keeps the player's name scrolling; anything else
        // starts again.
        let same = self.scene.as_ref().is_some_and(|scene| scene.kind == kind && scene.texts == texts);
        let keep_scroll = self.visible && same && kind == Kind::VolumeWithPlayer;
        let reduce = reduce_motion();
        let theme = self.theme();

        let mut lines = Vec::new();
        for (index, (text, frame)) in texts.iter().zip(&layout.lines).enumerate() {
            let (format, secondary) = self.formats.line(kind, index);
            let text_layout = text_layout(&self.dwrite, text, format, UNBOUNDED, frame.height as f32)?;
            let overflow = f64::from(metrics(&text_layout).widthIncludingTrailingWhitespace) - frame.width;
            lines.push(TextLine { layout: text_layout, frame: *frame, overflow, secondary, scroll: None });
        }

        let (glyph, warning) = match content {
            OsdContent::Volume { percent, .. } => (volume_glyph(*percent), false),
            OsdContent::Message { icon, .. } | OsdContent::Track { icon, .. } => (message_glyph(*icon), false),
            OsdContent::Error(_) => (WARNING_GLYPH, true),
        };
        let icon_width = (layout.icon.width + WINDOWS.gap) as f32;
        let icon = text_layout(&self.dwrite, &glyph.to_string(), &self.formats.icon, icon_width, layout.height as f32)?;

        let mut percent = None;
        match (content, layout.percent) {
            (OsdContent::Volume { percent: value, .. }, Some(frame)) => {
                let value = (*value).min(100);
                let text = crate::messages::percent(value);
                percent = Some(text_layout(&self.dwrite, &text, &self.formats.percent, frame.width as f32, frame.height as f32)?);
                let target = f64::from(value) / 100.0;
                let showing_volume = self.visible && self.scene.as_ref().is_some_and(|scene| scene.layout.bar.is_some());
                self.bar = if showing_volume && !reduce {
                    // From where the fill is on screen, at a constant speed:
                    // successive key repeats chain into one movement.
                    Bar { from: self.bar.at(now), to: target, started: Some(now) }
                } else {
                    Bar { from: target, to: target, started: None }
                };
            }
            _ => {}
        }

        let error = match (content, layout.error) {
            (OsdContent::Error(text), Some(frame)) => {
                let (error, _) = error_lines(&self.dwrite, &self.formats.error, text, frame.width)?;
                // Past three lines, the last one ends with « … ».
                let line_height = f64::from(metrics(&error).height) / f64::from(metrics(&error).lineCount.max(1));
                let shown = line_height * layout::ERROR_MAX_LINES as f64;
                unsafe { error.SetMaxHeight((shown + 0.5) as f32)? };
                let height = f64::from(metrics(&error).height).min(shown);
                Some((error, height))
            }
            _ => None,
        };

        let previous = self.scene.take();
        let (plan, remaining) = if keep_scroll {
            // The plan goes on, over the new layouts of the same lines.
            let plan = previous.as_ref().and_then(|scene| scene.plan.clone());
            for (line, old) in lines.iter_mut().zip(previous.iter().flat_map(|scene| &scene.lines)) {
                line.scroll = old.scroll;
            }
            let remaining = match (&plan, self.scroll) {
                (Some(plan), Some(started)) => (plan.total - now.duration_since(started).as_secs_f64()).max(0.0),
                _ => 0.0,
            };
            (plan, remaining)
        } else {
            let overflows: Vec<f64> = lines.iter().map(|line| line.overflow).collect();
            let plan = layout::plan_scroll(&overflows, style.scroll_speed, WINDOWS.fade, reduce);
            if let Some(plan) = &plan {
                for (line, scroll) in lines.iter_mut().zip(&plan.lines) {
                    line.scroll = *scroll;
                }
            }
            self.scroll = plan.as_ref().map(|_| now);
            self.scroll_ended = plan.is_none();
            let total = plan.as_ref().map_or(0.0, |plan| plan.total);
            debug!("osd: {kind:?} {:.0}×{:.0}, overflows {overflows:?}, scroll {total:.2} s", layout.width, layout.height);
            (plan, total)
        };
        drop(previous);

        let shadow = theme.shadow;
        let placement = Placement::current(layout.width, layout.height, &shadow);
        self.scene = Some(Scene { kind, texts, layout, theme, icon, warning, lines, percent, error, plan });
        self.present(placement, reduce, now);
        Ok(remaining)
    }

    /// The kind of bubble and its lines, with the style's options.
    fn texts(&self, content: &OsdContent, style: &Style) -> (Kind, Vec<String>) {
        match content {
            OsdContent::Volume { player, .. } if style.show_player && !player.is_empty() => {
                (Kind::VolumeWithPlayer, vec![player.clone()])
            }
            OsdContent::Volume { .. } => (Kind::Volume, vec![]),
            OsdContent::Message { text, .. } => (Kind::Message, vec![text.clone()]),
            OsdContent::Track { title, artist: Some(artist), .. } => (Kind::Track, vec![title.clone(), artist.clone()]),
            OsdContent::Track { title, artist: None, .. } => (Kind::Message, vec![title.clone()]),
            OsdContent::Error(text) => {
                let width = WINDOWS.text_width(style.width);
                let lines = error_lines(&self.dwrite, &self.formats.error, text, width).map_or(1, |(_, lines)| lines);
                (Kind::Error(lines.clamp(1, layout::ERROR_MAX_LINES)), vec![])
            }
        }
    }

    /// Puts the bubble on screen at `placement`, with the entry animation if
    /// it was hidden, or fading back in if it was fading out.
    fn present(&mut self, placement: Placement, reduce: bool, now: Instant) {
        let entering = !self.visible;
        self.placement = Some(placement);
        self.dirty = true;
        let seconds = if reduce { REDUCED_ENTRY_SECS } else { ENTRY_SECS };
        if entering {
            self.alpha = 0.0;
            let rise = if reduce { 0.0 } else { ENTRY_RISE };
            self.rise = rise;
            self.fade = Some(Fade { from: 0.0, to: 1.0, started: now, seconds, rise, hides: None });
        } else if self.fade.as_ref().is_some_and(|fade| fade.to < 1.0) || self.alpha < 1.0 {
            // From the current alpha: an interrupted fade-out comes back smoothly.
            if self.fade.as_ref().is_none_or(|fade| fade.to < 1.0) {
                self.fade = Some(Fade { from: self.alpha, to: 1.0, started: now, seconds, rise: 0.0, hides: None });
            }
        }
        self.frame(now);
        if entering && self.visible {
            debug!("osd: shown at {:?}, scale {}", placement.window, placement.scale);
        }
        // Above the windows that went topmost since the last show.
        let _ = unsafe {
            SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
        };
        self.start_timer();
    }

    fn fade_out(&mut self, generation: u64) {
        if !self.visible {
            return;
        }
        let now = Instant::now();
        self.fade = Some(Fade { from: self.alpha, to: 0.0, started: now, seconds: EXIT_SECS, rise: 0.0, hides: Some(generation) });
        self.start_timer();
    }

    /// One frame: steps the fade, the rise, the bar and the scroll to `now`,
    /// draws the pixels again if they changed, and puts them on screen.
    /// Stops the timer once nothing moves.
    fn frame(&mut self, now: Instant) {
        let mut moving = false;
        if let Some(fade) = &self.fade {
            let t = (now.duration_since(fade.started).as_secs_f64() / fade.seconds).min(1.0);
            // The entry reaches full opacity early, like the mock-ups; the
            // exit eases out.
            let eased = if fade.to >= 1.0 { (t * 1.7).min(1.0) } else { t * (2.0 - t) };
            self.alpha = fade.from + (fade.to - fade.from) * eased;
            self.rise = fade.rise * (1.0 - ease_out_back(t));
            if t >= 1.0 {
                let hides = fade.hides;
                self.fade = None;
                if hides.is_some_and(is_current) {
                    self.hide_now();
                    return;
                }
            } else {
                moving = true;
            }
        }
        if let Some(started) = self.bar.started {
            if now.duration_since(started).as_secs_f64() >= BAR_ANIMATION_SECS {
                self.bar.started = None;
            } else {
                moving = true;
            }
            self.dirty = true;
        }
        if let (Some(started), Some(plan)) = (self.scroll, self.scene.as_ref().and_then(|scene| scene.plan.as_ref())) {
            if !self.scroll_ended {
                self.dirty = true;
                if now.duration_since(started).as_secs_f64() >= plan.total {
                    self.scroll_ended = true;
                } else {
                    moving = true;
                }
            }
        }
        if self.dirty {
            match self.render(now) {
                Ok(()) => self.dirty = false,
                Err(e) => warn!("osd: cannot draw the bubble: {e}"),
            }
        }
        self.put_on_screen();
        if !moving {
            self.stop_timer();
        }
    }

    /// `UpdateLayeredWindow` with the pixels, the position and the alpha.
    fn put_on_screen(&mut self) {
        let (Some(placement), Some(surface)) = (self.placement, self.surface.as_ref()) else { return };
        let offset = (self.rise * placement.scale).round() as i32;
        let at = POINT { x: placement.window.0, y: placement.window.1 + offset };
        let size = SIZE { cx: surface.size.0, cy: surface.size.1 };
        let origin = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (self.alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let updated = unsafe {
            UpdateLayeredWindow(self.hwnd, None, Some(&at), Some(&size), Some(surface.dc), Some(&origin), COLORREF(0), Some(&blend), ULW_ALPHA)
        };
        if let Err(e) = updated {
            warn!("osd: UpdateLayeredWindow failed: {e}");
            return;
        }
        if !self.visible {
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            self.visible = true;
        }
    }

    fn hide_now(&mut self) {
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.visible = false;
        self.alpha = 0.0;
        self.rise = 0.0;
        // The texts' layouts go with the scene.
        self.scene = None;
        self.scroll = None;
        self.scroll_ended = true;
        self.bar.started = None;
        self.stop_timer();
    }

    fn start_timer(&mut self) {
        if !self.timer {
            self.timer = unsafe { SetTimer(Some(self.hwnd), TIMER_ID, FRAME_MS, None) } != 0;
        }
    }

    fn stop_timer(&mut self) {
        if self.timer {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_ID) };
            self.timer = false;
        }
    }

    /// Colours of the system now: high contrast, light or dark, accent.
    fn theme(&self) -> Theme {
        if high_contrast() {
            return Theme::high_contrast();
        }
        let dark = self.dark_override.unwrap_or_else(crate::win_theme::system_is_dark);
        let shade = if dark { UIColorType::AccentLight2 } else { UIColorType::AccentDark1 };
        let accent = self
            .ui
            .as_ref()
            .and_then(|ui| ui.GetColorValue(shade).ok())
            .map(|c| Rgba::new(c.R, c.G, c.B, f32::from(c.A) / 255.0));
        if dark {
            Theme::dark(accent)
        } else {
            Theme::light(accent)
        }
    }

    /// Draws the shadow and the bubble into the window's pixels.
    fn render(&mut self, now: Instant) -> WinResult<()> {
        let (Some(placement), Some(scene)) = (self.placement, self.scene.as_ref()) else { return Ok(()) };
        if self.surface.as_ref().is_none_or(|surface| surface.size != placement.size) {
            self.surface = None;
            self.surface = Some(Surface::new(placement.size)?);
        }
        if self.target.is_none() {
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            self.target = Some(unsafe { self.d2d.CreateDCRenderTarget(&properties)? });
            self.shadow = None;
        }
        let (Some(target), Some(surface)) = (self.target.as_ref(), self.surface.as_ref()) else { return Ok(()) };
        let bounds = RECT { left: 0, top: 0, right: placement.size.0, bottom: placement.size.1 };
        unsafe { target.BindDC(surface.dc, &bounds)? };

        let scale = placement.scale as f32;
        let shadow = shadow_bitmap(target, &mut self.shadow, &placement, scene)?;
        let rt: &ID2D1RenderTarget = target;
        unsafe {
            // One unit is one pixel at 100 %: the layout's units.
            rt.SetDpi(96.0 * scale, 96.0 * scale);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.SetTransform(&Matrix3x2::identity());
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            if let Some(shadow) = &shadow {
                rt.DrawBitmap(shadow, None, 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
            }
            let inset = Matrix3x2::translation(placement.inset.0 as f32 / scale, placement.inset.1 as f32 / scale);
            rt.SetTransform(&inset);
        }
        let drawn = draw_bubble(rt, scene, self.bar.at(now), self.scroll.map(|started| now.duration_since(started).as_secs_f64()));
        let ended = unsafe { rt.EndDraw(None, None) };
        if let Err(e) = &ended {
            if e.code() == D2DERR_RECREATE_TARGET {
                self.target = None;
                self.shadow = None;
            }
        }
        drawn.and(ended)
    }
}

/// The shadow as a bitmap of the window's size, made again only when the
/// bubble's size, place or theme changes.
fn shadow_bitmap(
    target: &ID2D1DCRenderTarget,
    cache: &mut Option<(ShadowKey, ID2D1Bitmap)>,
    placement: &Placement,
    scene: &Scene,
) -> WinResult<Option<ID2D1Bitmap>> {
    let spec = scene.theme.shadow;
    if spec.opacity <= 0.0 {
        return Ok(None);
    }
    let radius = scene.layout.corner_radius * placement.scale;
    let key = ShadowKey {
        size: placement.size,
        inset: placement.inset,
        bubble: placement.bubble,
        radius_px: radius.round() as i32,
        opacity_pct: (spec.opacity * 100.0).round() as i32,
    };
    if let Some((cached, bitmap)) = cache.as_ref() {
        if *cached == key {
            return Ok(Some(bitmap.clone()));
        }
    }
    let (width, height) = (placement.size.0 as usize, placement.size.1 as usize);
    let alpha = shadow::alpha(
        width,
        height,
        (f64::from(placement.inset.0), f64::from(placement.inset.1)),
        (f64::from(placement.bubble.0), f64::from(placement.bubble.1)),
        radius,
        &spec,
        placement.scale,
    );
    // Premultiplied black: only the alpha byte is set.
    let pixels: Vec<u8> = alpha.iter().flat_map(|&a| [0, 0, 0, a]).collect();
    let properties = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: (96.0 * placement.scale) as f32,
        dpiY: (96.0 * placement.scale) as f32,
    };
    let size = D2D_SIZE_U { width: width as u32, height: height as u32 };
    let bitmap = unsafe { target.CreateBitmap(size, Some(pixels.as_ptr().cast()), (width * 4) as u32, &properties)? };
    *cache = Some((key, bitmap.clone()));
    Ok(Some(bitmap))
}

/// The bubble, its top-left corner at the origin. `bar` is the fill shown;
/// `scrolled` the seconds since the scroll plan started.
fn draw_bubble(rt: &ID2D1RenderTarget, scene: &Scene, bar: f64, scrolled: Option<f64>) -> WinResult<()> {
    let theme = &scene.theme;
    let layout = &scene.layout;
    let brush = |color: Rgba| unsafe { rt.CreateSolidColorBrush(&color.d2d(), None) };
    let (w, h, r) = (layout.width as f32, layout.height as f32, layout.corner_radius as f32);
    let rounded = |inset: f32| D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: inset, top: inset, right: w - inset, bottom: h - inset },
        radiusX: (r - inset).max(0.0),
        radiusY: (r - inset).max(0.0),
    };
    unsafe {
        rt.FillRoundedRectangle(&rounded(0.0), &brush(theme.background)?);
        rt.DrawRoundedRectangle(&rounded(-0.5), &brush(theme.border)?, 1.0, None);
        if let Some(inner) = theme.inner_border {
            rt.DrawRoundedRectangle(&rounded(0.5), &brush(inner)?, 1.0, None);
        }
        let icon_color = if scene.warning { theme.warning } else { theme.primary };
        let origin = Vector2 { X: layout.icon.x as f32, Y: layout.icon.y as f32 };
        rt.DrawTextLayout(origin, &scene.icon, &brush(icon_color)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }

    if let Some(frame) = layout.bar {
        let rect = |width: f64| D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: frame.x as f32,
                top: frame.y as f32,
                right: (frame.x + width) as f32,
                bottom: (frame.y + frame.height) as f32,
            },
            radiusX: (frame.height / 2.0) as f32,
            radiusY: (frame.height / 2.0) as f32,
        };
        unsafe {
            rt.FillRoundedRectangle(&rect(frame.width), &brush(theme.track)?);
            let fill = frame.width * bar.clamp(0.0, 1.0);
            if fill > 0.0 {
                rt.FillRoundedRectangle(&rect(fill), &brush(theme.accent)?);
            }
        }
    }
    if let (Some(percent), Some(frame)) = (&scene.percent, layout.percent) {
        let origin = Vector2 { X: frame.x as f32, Y: frame.y as f32 };
        unsafe { rt.DrawTextLayout(origin, percent, &brush(theme.secondary)?, D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }

    for line in &scene.lines {
        let color = if line.secondary { theme.secondary } else { theme.primary };
        let (shift, edges) = match (&scene.plan, line.scroll, scrolled) {
            (Some(plan), Some(scroll), Some(seconds)) => {
                let seconds = seconds.min(plan.total);
                (layout::value_at(&plan.shift(&scroll), seconds), EdgeOpacity::during(plan, &scroll, seconds))
            }
            _ => (0.0, EdgeOpacity::resting(line.overflow)),
        };
        draw_line(rt, line, &brush(color)?, shift, edges)?;
    }

    if let (Some((error, height)), Some(frame)) = (&scene.error, layout.error) {
        let origin = Vector2 { X: frame.x as f32, Y: (frame.y + (frame.height - height) / 2.0) as f32 };
        unsafe { rt.DrawTextLayout(origin, error, &brush(theme.primary)?, D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }
    Ok(())
}

/// One line, moved left by `shift`, clipped to its frame, its ends faded
/// by a gradient opacity mask.
fn draw_line(rt: &ID2D1RenderTarget, line: &TextLine, brush: &ID2D1SolidColorBrush, shift: f64, edges: EdgeOpacity) -> WinResult<()> {
    let frame = line.frame;
    let clip = D2D_RECT_F {
        left: frame.x as f32,
        top: (frame.y - CLIP_SLACK) as f32,
        right: (frame.x + frame.width) as f32,
        bottom: (frame.y + frame.height + CLIP_SLACK) as f32,
    };
    let origin = Vector2 { X: (frame.x + shift) as f32, Y: frame.y as f32 };
    if edges == EdgeOpacity::NONE {
        unsafe {
            rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.DrawTextLayout(origin, &line.layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            rt.PopAxisAlignedClip();
        }
        return Ok(());
    }
    let fade = (WINDOWS.fade / frame.width).clamp(0.0, 0.5) as f32;
    let stop = |position: f32, alpha: f64| D2D1_GRADIENT_STOP {
        position,
        color: D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: alpha as f32 },
    };
    let stops = [
        stop(0.0, edges.left),
        stop(fade, edges.middle),
        stop(1.0 - fade, edges.middle),
        stop(1.0, edges.right),
    ];
    let mask = unsafe {
        let stops = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 { X: clip.left, Y: 0.0 },
            endPoint: Vector2 { X: clip.right, Y: 0.0 },
        };
        rt.CreateLinearGradientBrush(&ends, None, &stops)?
    };
    let parameters = D2D1_LAYER_PARAMETERS {
        contentBounds: clip,
        geometricMask: ManuallyDrop::new(None),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.0,
        opacityBrush: ManuallyDrop::new(Some(mask.cast::<ID2D1Brush>()?)),
        layerOptions: D2D1_LAYER_OPTIONS_NONE,
    };
    unsafe {
        rt.PushLayer(&parameters, None::<&ID2D1Layer>);
        rt.DrawTextLayout(origin, &line.layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        rt.PopLayer();
    }
    // The layer holds its own references while pushed.
    drop(ManuallyDrop::into_inner(parameters.opacityBrush));
    Ok(())
}

/// Overshoots a little before settling: the entry's bounce.
fn ease_out_back(t: f64) -> f64 {
    const C1: f64 = 1.25;
    const C3: f64 = C1 + 1.0;
    1.0 + C3 * (t - 1.0).powi(3) + C1 * (t - 1.0).powi(2)
}

fn volume_glyph(percent: u8) -> char {
    VOLUME_GLYPHS[match percent {
        0 => 0,
        1..=33 => 1,
        34..=66 => 2,
        _ => 3,
    }]
}

/// Segoe Fluent Icons / MDL2: Play, Pause, Next, Previous, Mute, Shuffle,
/// RepeatAll, Download.
fn message_glyph(icon: OsdIcon) -> char {
    match icon {
        OsdIcon::Play => '\u{E768}',
        OsdIcon::Pause => '\u{E769}',
        OsdIcon::Next => '\u{E893}',
        OsdIcon::Previous => '\u{E892}',
        OsdIcon::Muted => '\u{E74F}',
        OsdIcon::Shuffle => '\u{E8B1}',
        OsdIcon::Repeat => '\u{E8EE}',
        OsdIcon::Update => '\u{E896}',
    }
}

/// Settings → Accessibility → Visual effects → « Animation effects » off.
/// Read at each show.
fn reduce_motion() -> bool {
    let mut enabled = BOOL(1);
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && !enabled.as_bool()
}

/// Settings → Accessibility → Contrast themes.
fn high_contrast() -> bool {
    let mut contrast = HIGHCONTRASTW { cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&mut contrast as *mut HIGHCONTRASTW).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// The bubble's window: layered (per-pixel alpha), transparent to the
/// mouse, never activated, topmost, out of the taskbar and Alt+Tab.
fn create_window() -> WinResult<HWND> {
    let instance = unsafe { GetModuleHandleW(None)? };
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    // Fails harmlessly if the class exists already.
    unsafe { RegisterClassExW(&class) };
    unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("Tinydial"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_TIMER if wparam.0 == TIMER_ID => {
            OSD.with(|cell| {
                // Skips a frame rather than panic if the OSD is being updated.
                if let Ok(mut slot) = cell.try_borrow_mut() {
                    if let Some(osd) = slot.as_mut() {
                        osd.frame(Instant::now());
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        // The bubble places and scales itself at each show.
        WM_DPICHANGED => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

// ---- `--osd-remote` (dev): forced theme and a known background ----

thread_local! {
    static BACKDROP: RefCell<Option<HWND>> = const { RefCell::new(None) };
}

/// Forces the bubble light (`Some(false)`), dark (`Some(true)`), or back to
/// the system's theme (`None`), from the next show.
pub fn remote_appearance(dark: Option<bool>) {
    OSD.with(|cell| {
        if let Some(osd) = cell.borrow_mut().as_mut() {
            osd.dark_override = dark;
        }
    });
}

/// A plain band behind the bubble, as a known background: `white`,
/// `black`, or `none` to remove it. 1000 × 200 px at the bottom of the
/// screen that holds the mouse, transparent to the mouse.
pub fn remote_backdrop(kind: &str) {
    BACKDROP.with(|cell| {
        if let Some(old) = cell.borrow_mut().take() {
            let _ = unsafe { DestroyWindow(old) };
        }
        let color = match kind {
            "white" => 0x00FF_FFFF,
            "black" => 0x0000_0000,
            "none" => return,
            other => {
                warn!("osd remote: backdrop {other:?} is not supported on Windows (white, black, none)");
                return;
            }
        };
        match backdrop_window(color) {
            Ok(hwnd) => *cell.borrow_mut() = Some(hwnd),
            Err(e) => warn!("osd remote: cannot create the backdrop: {e}"),
        }
    });
}

fn backdrop_window(color: u32) -> WinResult<HWND> {
    let instance = unsafe { GetModuleHandleW(None)? };
    let class_name = if color == 0 { w!("TINYDIAL_BACKDROP_BLACK") } else { w!("TINYDIAL_BACKDROP_WHITE") };
    let brush: HBRUSH = unsafe { CreateSolidBrush(COLORREF(color)) };
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(backdrop_proc),
        hInstance: instance.into(),
        lpszClassName: class_name,
        hbrBackground: brush,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&class) };
    let (work, scale) = bubble_screen();
    let (width, height) = ((1000.0 * scale) as i32, (200.0 * scale) as i32);
    let x = work.left + (work.right - work.left - width) / 2;
    let y = work.bottom - height;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name,
            w!("Tinydial backdrop"),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            None,
        )?
    };
    unsafe {
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    // Under the bubble, which goes back on top at its next show.
    OSD.with(|cell| {
        if let Some(osd) = cell.borrow().as_ref() {
            let _ = unsafe {
                SetWindowPos(osd.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
            };
        }
    });
    Ok(hwnd)
}

unsafe extern "system" fn backdrop_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{Lang, Text, BUBBLE_ERRORS};

    /// SPEC §5, E-1: every bubble message fits on 2 lines at the default
    /// width and on 3 at the minimum, measured with the bubble's font, in
    /// both languages. The macOS permission message is not shown on Windows.
    #[test]
    fn messages_fit_the_bubble() {
        for lang in Lang::ALL {
            for text in BUBBLE_ERRORS.into_iter().filter(|&text| text != Text::SpotifyNotPermitted) {
                let message = text.in_lang(lang);
                let at_default = wrapped_lines(message, WINDOWS.text_width(280.0));
                let at_minimum = wrapped_lines(message, WINDOWS.text_width(260.0));
                assert!(at_default <= 2, "« {message} » takes {at_default} lines at 280 px");
                assert!(at_minimum <= 3, "« {message} » takes {at_minimum} lines at 260 px");
            }
        }
        assert_eq!(wrapped_lines("Spotify ne répond pas", WINDOWS.text_width(280.0)), 1);
    }

    #[test]
    fn glyphs() {
        assert_eq!(volume_glyph(0), '\u{E992}');
        assert_eq!(volume_glyph(33), '\u{E993}');
        assert_eq!(volume_glyph(34), '\u{E994}');
        assert_eq!(volume_glyph(100), '\u{E995}');
    }

    #[test]
    fn entry_bounce_ends_in_place() {
        assert!(ease_out_back(0.0).abs() < 1e-9);
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-9);
    }
}
