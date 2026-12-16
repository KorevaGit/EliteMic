//! What egui cannot do for a window on Windows: keep it above the taskbar, give it a title
//! bar in the app's theme, place the tray menu in real pixels on the right monitor (egui works
//! in points of one scale, which is wrong on a second monitor with another scale), and tell
//! the user when the window could not start at all.

use windows::core::{BOOL, HSTRING, PCWSTR};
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
pub fn dark_title(title: &str, dark: bool) {
    let Some(hwnd) = own(title) else { return };
    let value = BOOL::from(dark);
    for attribute in DARK_TITLE {
        let done = unsafe { DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(attribute as i32), &value as *const _ as *const _, size_of::<BOOL>() as u32) };
        if done.is_ok() {
            break;
        }
    }
}

/// Puts the borderless menu at the pointer (physical pixels) on the pointer's monitor, rounds
/// its corners where Windows can (11), and brings it forward. False until the window exists.
pub fn place_menu(title: &str, pointer: (i32, i32)) -> bool {
    let Some(hwnd) = own(title) else { return false };
    let monitor = unsafe { MonitorFromPoint(POINT { x: pointer.0, y: pointer.1 }, MONITOR_DEFAULTTONEAREST) };
    let (Some(r), Some(w)) = (rect(hwnd), work_area(monitor)) else { return false };
    let (x, y) = menu_corner((w.left, w.top, w.right, w.bottom), (r.right - r.left, r.bottom - r.top), pointer);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(CORNERS as i32), &ROUND as *const _ as *const _, size_of::<u32>() as u32);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_SHOWWINDOW);
        let _ = SetForegroundWindow(hwnd);
    }
    true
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
