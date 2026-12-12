//! Spike (dev tool, Windows): can the bubble get Windows' real acrylic blur
//! and still let clicks through? SPEC §5 leaves it « à vérifier en C1 »;
//! the bubble itself uses a nearly opaque background meanwhile.
//!
//! `tinydial --osd-acrylic-spike` shows three test windows of the bubble's size,
//! stacked at the bubble's place above the taskbar, for 15 s, each with its
//! name written in it:
//! - `dwm-layered`: DWM's system backdrop (`DWMSBT_TRANSIENTWINDOW`, the
//!   acrylic of flyouts) on a window that is layered and transparent to
//!   the mouse, as the bubble needs;
//! - `dwm-plain`: the same backdrop on a plain window (clicks do not go
//!   through): the reference of what the backdrop looks like;
//! - `accent`: the undocumented `SetWindowCompositionAttribute` acrylic
//!   (Windows 10 1803+) on a layered, mouse-transparent window.
//!
//! To note for each: blur visible or not, corners, light and dark modes,
//! « Transparency effects » off, and whether a click on it reaches the
//! window under it. To remove once decided.

use std::cell::RefCell;

use tracing::{info, warn};
use windows::core::{s, w, Result as WinResult, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowTextW, RegisterClassExW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, HTTRANSPARENT, HWND_TOPMOST, LWA_ALPHA, MA_NOACTIVATE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::layout::{self, WINDOWS};

const CLASS_NAME: PCWSTR = w!("TINYDIAL_ACRYLIC_SPIKE");
/// `WCA_ACCENT_POLICY` and `ACCENT_ENABLE_ACRYLICBLURBEHIND` (undocumented).
const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

#[derive(Clone, Copy, Debug)]
enum Variant {
    DwmLayered,
    DwmPlain,
    Accent,
}

const VARIANTS: [(Variant, PCWSTR); 3] = [
    (Variant::DwmLayered, w!("dwm-layered")),
    (Variant::DwmPlain, w!("dwm-plain")),
    (Variant::Accent, w!("accent")),
];

thread_local! {
    static WINDOWS_SHOWN: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

/// Shows the test windows (main thread).
pub fn show() {
    let (work, scale) = super::windows::cursor_screen();
    let px = |v: f64| (v * scale).round() as i32;
    let (width, height) = (px(280.0), px(WINDOWS.heights[1]));
    let mut bottom = work.bottom - px(layout::WINDOWS_BOTTOM_MARGIN);
    let dark = crate::win_theme::system_is_dark();
    for (variant, name) in VARIANTS {
        let x = work.left + (work.right - work.left - width) / 2;
        let y = bottom - height;
        bottom = y - px(16.0);
        match create(variant, name, (x, y, width, height), dark) {
            Ok(hwnd) => {
                info!("acrylic spike: {variant:?} shown");
                WINDOWS_SHOWN.with(|shown| shown.borrow_mut().push(hwnd));
            }
            Err(e) => warn!("acrylic spike: {variant:?} failed: {e}"),
        }
    }
}

/// Closes the test windows (main thread).
pub fn close() {
    WINDOWS_SHOWN.with(|shown| {
        for hwnd in shown.borrow_mut().drain(..) {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    });
}

fn create(variant: Variant, name: PCWSTR, (x, y, width, height): (i32, i32, i32, i32), dark: bool) -> WinResult<HWND> {
    let instance = unsafe { GetModuleHandleW(None)? };
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&class) };
    let mut style = WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
    let layered = !matches!(variant, Variant::DwmPlain);
    if layered {
        style |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
    }
    let hwnd = unsafe {
        CreateWindowExW(style, CLASS_NAME, name, WS_POPUP, x, y, width, height, None, None, Some(instance.into()), None)?
    };
    unsafe {
        if layered {
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        }
        let dark_mode: i32 = dark.into();
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark_mode as *const i32).cast(), 4);
        let corners = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&corners as *const _ as *const i32).cast(), 4);
        match variant {
            Variant::DwmLayered | Variant::DwmPlain => {
                let margins = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
                if let Err(e) = DwmExtendFrameIntoClientArea(hwnd, &margins) {
                    warn!("acrylic spike: {variant:?}: DwmExtendFrameIntoClientArea: {e}");
                }
                let backdrop = DWMSBT_TRANSIENTWINDOW;
                if let Err(e) = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, (&backdrop as *const _ as *const i32).cast(), 4) {
                    warn!("acrylic spike: {variant:?}: DWMWA_SYSTEMBACKDROP_TYPE: {e}");
                }
            }
            Variant::Accent => set_accent(hwnd, dark),
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    Ok(hwnd)
}

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    /// `0xAABBGGRR`.
    gradient: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut std::ffi::c_void,
    size: usize,
}

type SetWindowCompositionAttribute = unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;

/// The undocumented acrylic of Windows 10 (1803+), tinted like the bubble.
fn set_accent(hwnd: HWND, dark: bool) {
    let Ok(user32) = (unsafe { GetModuleHandleW(w!("user32.dll")) }) else { return };
    let Some(address) = (unsafe { GetProcAddress(user32, s!("SetWindowCompositionAttribute")) }) else {
        warn!("acrylic spike: no SetWindowCompositionAttribute");
        return;
    };
    // SAFETY: the documented-by-usage signature of this user32 export.
    let set: SetWindowCompositionAttribute = unsafe { std::mem::transmute(address) };
    let gradient = if dark { 0xCC2C_2C2C } else { 0xCCF9_F9F9 };
    let mut policy = AccentPolicy { state: ACCENT_ENABLE_ACRYLICBLURBEHIND, flags: 2, gradient, animation: 0 };
    let mut data = CompositionData {
        attribute: WCA_ACCENT_POLICY,
        data: (&mut policy as *mut AccentPolicy).cast(),
        size: std::mem::size_of::<AccentPolicy>(),
    };
    let ok = unsafe { set(hwnd, &mut data) };
    info!("acrylic spike: SetWindowCompositionAttribute returned {ok}");
}

/// Paints the window's name in the middle, over a transparent client area
/// (black with no alpha: the backdrop shows through).
fn paint(hwnd: HWND) -> WinResult<()> {
    let mut rect = Default::default();
    unsafe { GetClientRect(hwnd, &mut rect)? };
    let d2d: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
    let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
    let properties = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    let size = D2D_SIZE_U { width: (rect.right - rect.left) as u32, height: (rect.bottom - rect.top) as u32 };
    let hwnd_properties = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
    let target = unsafe { d2d.CreateHwndRenderTarget(&properties, &hwnd_properties)? };
    let mut name = [0u16; 64];
    let length = unsafe { GetWindowTextW(hwnd, &mut name) } as usize;
    let format = unsafe {
        dwrite.CreateTextFormat(
            w!("Segoe UI"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            20.0,
            w!(""),
        )?
    };
    unsafe { format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)? };
    let layout = unsafe { dwrite.CreateTextLayout(&name[..length], &format, size.width as f32, size.height as f32)? };
    let dark = crate::win_theme::system_is_dark();
    let text = if dark { 1.0 } else { 0.0 };
    unsafe {
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        target.BeginDraw();
        target.Clear(Some(&D2D1_COLOR_F::default()));
        let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F { r: text, g: text, b: text, a: 0.9 }, None)?;
        target.DrawTextLayout(windows_numerics::Vector2 { X: 16.0, Y: 0.0 }, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        target.EndDraw(None, None)?;
    }
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => {
            let mut paint_struct = PAINTSTRUCT::default();
            unsafe { BeginPaint(hwnd, &mut paint_struct) };
            if let Err(e) = paint(hwnd) {
                warn!("acrylic spike: paint failed: {e}");
            }
            let _ = unsafe { EndPaint(hwnd, &paint_struct) };
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}
