//! Windows tray: `elitemic-gui --tray`, started at every login (installer: `HKLM\...\Run`) and
//! by the window, so closing the window leaves EliteMic in the tray. The filter itself lives in
//! the audio engine and works without either; the tray shows its state (green working, red
//! off, like the EliteSIP tray), flips it, and in the background:
//! - a minute after login asks the updater task to look at the channel, like EliteSIP;
//! - when the default microphone has no filter (a headset plugged in later), starts the SYSTEM
//!   task that puts it on, at most every five minutes.
//!
//! Left click opens the window, right click a native menu. One tray and one window per user
//! session (named mutexes `Local\EliteMic.Tray`, `Local\EliteMic.Window`).

use std::env;
use std::process::Command;
use std::time::{Duration, Instant};

use elitemic_host::link::Link;
use elitemic_host::mic;
use elitemic_host::settings::Settings;
use windows::core::{w, HSTRING, PCWSTR};
// A hidden top-level window, not a message-only one: only those get "TaskbarCreated".
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::brand;

const ICON: usize = 32;
const ON: [u8; 3] = [0x00, 0xff, 0x00];
const OFF: [u8; 3] = [0xff, 0x00, 0x00];
const NOTIFY: u32 = WM_APP + 1;
const TIMER: usize = 1;
const OPEN: usize = 1;
const SWITCH: usize = 2;
const RESET: usize = 3;
const QUIT: usize = 4;
pub const TRAY_CLASS: PCWSTR = w!("EliteMicTray");
pub const WINDOW_TITLE: &str = "EliteMic";
const ATTACH_EVERY: Duration = Duration::from_secs(5 * 60);

/// Holds a named mutex for the life of the process; false if another process holds it.
fn claim(name: &str) -> bool {
    let handle = unsafe { CreateMutexW(None, true, &HSTRING::from(name)) };
    handle.is_ok() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS
}

/// The window is already open in this session: bring it forward and report true.
pub fn show_existing_window() -> bool {
    if claim(r"Local\EliteMic.Window") {
        return false;
    }
    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from(WINDOW_TITLE)) } {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
    true
}

fn spawn_self(args: &[&str]) {
    use std::os::windows::process::CommandExt;
    if let Ok(exe) = env::current_exe() {
        let _ = Command::new(exe).args(args).creation_flags(0x0000_0008 /* DETACHED_PROCESS */).spawn();
    }
}

/// Started by the window; a running tray keeps its mutex and the new one exits at once.
pub fn spawn() {
    if unsafe { FindWindowW(TRAY_CLASS, PCWSTR::null()) }.is_err() {
        spawn_self(&[elitemic_host::autostart::TRAY_ARG]);
    }
}

pub fn status_text(bypass: bool) -> &'static str {
    if bypass {
        "Выключено: голоса вокруг не убираются"
    } else {
        "Работает: убирает голоса вокруг"
    }
}

fn set_bypass(bypass: bool) {
    if let Ok(link) = Link::open() {
        link.set_bypass(bypass);
    }
    let mut settings = Settings::load();
    settings.bypass = bypass;
    let _ = settings.save();
}

fn icon(rgb: [u8; 3]) -> HICON {
    let rgba = brand::mark_rgba(ICON, rgb);
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: ICON as i32,
        biHeight: -(ICON as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut bits = std::ptr::null_mut();
    unsafe {
        let Ok(color) = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) else { return HICON::default() };
        let out = std::slice::from_raw_parts_mut(bits as *mut u8, ICON * ICON * 4);
        for (dst, src) in out.as_chunks_mut::<4>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
            *dst = [src[2], src[1], src[0], src[3]];
        }
        let mask = CreateBitmap(ICON as i32, ICON as i32, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

struct Tray {
    hwnd: HWND,
    icons: [HICON; 2],
    link: Option<Link>,
    shown: Option<bool>,
    settings_bypass: bool,
    started: Instant,
    update_asked: bool,
    attach_asked: Option<Instant>,
}

static mut TRAY: Option<Tray> = None;

#[allow(static_mut_refs)]
fn tray() -> Option<&'static mut Tray> {
    // The tray lives on one thread: the window procedure and the message loop.
    unsafe { TRAY.as_mut() }
}

impl Tray {
    fn data(&self, bypass: bool) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: NOTIFY,
            hIcon: self.icons[bypass as usize],
            ..Default::default()
        };
        let tip: Vec<u16> = format!("EliteMic — {}", status_text(bypass).to_lowercase()).encode_utf16().collect();
        let n = tip.len().min(data.szTip.len() - 1);
        data.szTip[..n].copy_from_slice(&tip[..n]);
        data
    }

    fn bypass(&mut self) -> bool {
        if self.link.is_none() {
            self.link = Link::open().ok();
        }
        self.link.as_ref().map_or(self.settings_bypass, Link::bypass)
    }

    fn refresh(&mut self, force: bool) {
        let bypass = self.bypass();
        if force || self.shown != Some(bypass) {
            let data = self.data(bypass);
            unsafe {
                if self.shown.is_none() || force {
                    let _ = Shell_NotifyIconW(NIM_ADD, &data);
                }
                let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
            }
            self.shown = Some(bypass);
        }
    }

    fn background(&mut self) {
        if !self.update_asked && self.started.elapsed() >= Duration::from_secs(60) {
            self.update_asked = true;
            let _ = elitemic_host::update::request_check();
        }
        if self.attach_asked.is_some_and(|at| at.elapsed() < ATTACH_EVERY) {
            return;
        }
        let Ok(status) = mic::status() else { return };
        if status.default_source.as_deref().is_some_and(|d| !status.is_filtered(d)) {
            self.attach_asked = Some(Instant::now());
            let _ = mic::request_attach();
        }
    }

    fn menu(&mut self) {
        let bypass = self.bypass();
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let state = HSTRING::from(status_text(bypass));
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &state);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Открыть EliteMic"));
            let _ = AppendMenuW(menu, MF_STRING | if bypass { MF_UNCHECKED } else { MF_CHECKED }, SWITCH, w!("Убирать голоса вокруг"));
            let _ = AppendMenuW(menu, MF_STRING, RESET, w!("Запомнить голос заново"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Убрать из трея"));
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            let _ = SetForegroundWindow(self.hwnd);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, at.x, at.y, None, self.hwnd, None);
            let _ = DestroyMenu(menu);
            match chosen.0 as usize {
                OPEN => spawn_self(&[]),
                SWITCH => {
                    set_bypass(!bypass);
                    self.refresh(false);
                }
                RESET => {
                    if let Some(link) = &self.link {
                        link.request_reset();
                    }
                }
                QUIT => {
                    let _ = DestroyWindow(self.hwnd);
                }
                _ => {}
            }
        }
    }
}

extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    match message {
        NOTIFY => match lparam.0 as u32 {
            WM_LBUTTONUP => spawn_self(&[]),
            WM_RBUTTONUP => {
                if let Some(t) = tray() {
                    t.menu();
                }
            }
            _ => {}
        },
        WM_TIMER => {
            if let Some(t) = tray() {
                t.refresh(false);
                t.background();
            }
        }
        WM_DESTROY => {
            if let Some(t) = tray() {
                let data = t.data(false);
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &data);
                }
            }
            unsafe { PostQuitMessage(0) };
        }
        // Explorer restarted: its tray forgot every icon.
        m if m == taskbar_created => {
            if let Some(t) = tray() {
                t.refresh(true);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

pub fn run() {
    if !claim(r"Local\EliteMic.Tray") {
        return;
    }
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: TRAY_CLASS, ..Default::default() };
        RegisterClassW(&class);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), TRAY_CLASS, w!("EliteMic tray"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(module.into()), None) else {
            return;
        };
        let settings = Settings::load();
        TRAY = Some(Tray {
            hwnd,
            icons: [icon(ON), icon(OFF)],
            link: None,
            shown: None,
            settings_bypass: settings.bypass,
            started: Instant::now(),
            update_asked: false,
            attach_asked: None,
        });
        if let Some(t) = tray() {
            t.refresh(false);
        }
        SetTimer(Some(hwnd), TIMER, 500, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
