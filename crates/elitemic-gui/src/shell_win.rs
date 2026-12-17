//! What egui cannot do for a window on Windows: keep it above the taskbar, give it a title
//! bar in the app's theme, place the tray menu in real pixels on the right monitor (egui works
//! in points of one scale, which is wrong on a second monitor with another scale), and tell
//! the user when the window could not start at all.

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;

/// DWMWA_USE_IMMERSIVE_DARK_MODE: 20 since Windows 10 2004, 19 on the builds before it.
const DARK_TITLE: [u32; 2] = [20, 19];
/// DWMWA_WINDOW_CORNER_PREFERENCE (Windows 11) and DWMWCP_ROUND.
const CORNERS: u32 = 33;
const ROUND: u32 = 2;
/// DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR (Windows 11).
const BORDER_COLOR: u32 = 34;
const CAPTION_COLOR: u32 = 35;
const CAPTION_TEXT_COLOR: u32 = 36;

/// This process's top-level window with the title (another EliteMic may show the same one).
fn own(title: &str) -> Option<HWND> {
    let title = HSTRING::from(title);
    let mut after = None;
    loop {
        let hwnd = unsafe { FindWindowExW(None, after, PCWSTR::null(), &title) }.ok()?;
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == unsafe { GetCurrentProcessId() } {
            return Some(hwnd);
        }
        after = Some(hwnd);
    }
}

/// A monitor's work area (without the taskbar) as (left, top, right, bottom).
pub fn work_area_of(monitor: HMONITOR) -> Option<(i32, i32, i32, i32)> {
    work_area(monitor).map(|w| (w.left, w.top, w.right, w.bottom))
}

fn work_area(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool().then_some(info.rcWork)
}

fn rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect)
}

fn move_to(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Where a window of this size goes so that it stays inside the area; the top left wins when
/// it is larger than the area.
pub fn inside(area: (i32, i32, i32, i32), size: (i32, i32), at: (i32, i32)) -> (i32, i32) {
    let (left, top, right, bottom) = area;
    (at.0.min(right - size.0).max(left), at.1.min(bottom - size.1).max(top))
}

/// The tray menu's corner: at the pointer, above it when it would go under a bottom taskbar.
pub fn menu_corner(area: (i32, i32, i32, i32), size: (i32, i32), pointer: (i32, i32)) -> (i32, i32) {
    let y = if pointer.1 + size.1 > area.3 { pointer.1 - size.1 } else { pointer.1 };
    inside(area, size, (pointer.0, y))
}

/// Moves the window back above the taskbar and onto its monitor after it grew.
pub fn keep_on_screen(title: &str) {
    let Some(hwnd) = own(title) else { return };
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return;
    }
    let (Some(r), Some(w)) = (rect(hwnd), work_area(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })) else { return };
    let (x, y) = inside((w.left, w.top, w.right, w.bottom), (r.right - r.left, r.bottom - r.top), (r.left, r.top));
    if (x, y) != (r.left, r.top) {
        move_to(hwnd, x, y);
    }
}

/// The title bar follows the app's theme instead of staying white over a dark window.
/// EliteSIP's `Theme/SystemCaption.cs`: the system title bar, dark or light with the app,
/// rounded corners, and on Windows 11 the caption and border in the window's own colour with
/// the app's text colour, so no accent line separates the bar from the content. Windows 10
/// ignores the colours and keeps the plain dark or light bar, which matches the palettes.
pub fn system_caption(title: &str, palette: &crate::theme::Palette) {
    let Some(hwnd) = own(title) else { return };
    let set = |attribute: u32, value: u32| unsafe {
        DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(attribute as i32), &value as *const _ as *const _, size_of::<u32>() as u32).is_ok()
    };
    let dark = palette.dark as u32;
    if !set(DARK_TITLE[0], dark) {
        set(DARK_TITLE[1], dark);
    }
    set(CORNERS, ROUND);
    let colorref = |c: eframe::egui::Color32| c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16;
    set(BORDER_COLOR, colorref(palette.window));
    set(CAPTION_COLOR, colorref(palette.window));
    set(CAPTION_TEXT_COLOR, colorref(palette.ink));
}

/// Every window of this process draws in real pixels, whatever the monitor's scale. Without
/// it Windows hands a process that has no window of its own (the tray) the pointer position
/// already divided by the scale, and the menu opens far from the icon.
pub fn per_monitor_dpi() {
    use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Puts the borderless menu, still hidden, at the pointer (physical pixels) on the pointer's
/// monitor and rounds its corners: Windows 11 does it itself, on Windows 10 a window region
/// cuts them. False until the window exists.
pub fn place_menu(title: &str, pointer: (i32, i32)) -> bool {
    use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let Some(hwnd) = own(title) else { return false };
    let monitor = unsafe { MonitorFromPoint(POINT { x: pointer.0, y: pointer.1 }, MONITOR_DEFAULTTONEAREST) };
    let (Some(r), Some(w)) = (rect(hwnd), work_area(monitor)) else { return false };
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    let (x, y) = menu_corner((w.left, w.top, w.right, w.bottom), (width, height), pointer);
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        let rounded = DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(CORNERS as i32), &ROUND as *const _ as *const _, size_of::<u32>() as u32);
        if rounded.is_err() {
            let diameter = (24.0 * GetDpiForWindow(hwnd) as f32 / 96.0).round() as i32;
            // The system owns the region after SetWindowRgn.
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, diameter, diameter);
            SetWindowRgn(hwnd, Some(region), true);
        }
    }
    true
}

/// The menu, placed and drawn at least once, takes the focus it needs to close on a click elsewhere.
pub fn focus(title: &str) {
    if let Some(hwnd) = own(title) {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// The window has no console: a failure to start is shown, not swallowed.
pub fn fatal(message: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(message), &HSTRING::from("EliteMic"), MB_OK | MB_ICONERROR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: (i32, i32, i32, i32) = (0, 0, 1920, 1040);

    #[test]
    fn window_grown_under_the_taskbar_moves_up() {
        assert_eq!(inside(AREA, (450, 900), (700, 400)), (700, 140));
        assert_eq!(inside(AREA, (450, 300), (700, 400)), (700, 400));
        // Taller than the screen: the caption stays reachable.
        assert_eq!(inside(AREA, (450, 1200), (700, 400)), (700, 0));
        // A monitor to the left of the main one.
        assert_eq!(inside((-1280, 0, 0, 984), (450, 300), (-200, 800)), (-450, 684));
    }

    #[test]
    fn menu_opens_above_a_bottom_taskbar_and_below_a_top_one() {
        assert_eq!(menu_corner(AREA, (325, 200), (1800, 1060)), (1595, 840));
        assert_eq!(menu_corner((0, 40, 1920, 1080), (325, 200), (1800, 20)), (1595, 40));
    }
}
