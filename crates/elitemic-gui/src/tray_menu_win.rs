//! The tray menu on Windows, drawn like EliteSIP's (`Shell/TrayMenu.xaml` on `Panel/Graphite.xaml`'s
//! `PanelProfileMenuStyle`): a 12 px rounded surface with the vertical gradient, the light top
//! edge and a soft shadow, 38 px rows with an icon column, hover in 8 px rounded tiles, a tick
//! for the switch. Like WPF's ContextMenu it is a layered popup of the tray process itself,
//! opened at the pointer in real pixels on the pointer's monitor: it appears at once, without
//! another process starting, an OpenGL context or a window flashing at the wrong place.
//! Drawn with GDI+ (antialiased shapes and text with alpha) into a premultiplied bitmap.

use std::cell::{Cell, RefCell};
// GDI+ has a status constant named `Ok`.
use std::result::Result::Ok;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use eframe::egui::Color32;
use elitemic_host::settings::Settings;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::theme::Palette;

const CLASS: PCWSTR = w!("EliteMicTrayMenu");
const PARGB: i32 = 0x000E_200B;
const WM_MOUSELEAVE: u32 = 0x02A3;
// EliteSIP's values, in device-independent pixels.
const MARGIN: f32 = 8.0;
const PAD: f32 = 6.0;
const ROW: f32 = 38.0;
const SEPARATOR: f32 = 11.0;
const MIN_ROW_WIDTH: f32 = 230.0;
const FONT: f32 = 13.0;
const RADIUS: f32 = 12.0;
const ROW_RADIUS: f32 = 8.0;

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Status,
    Separator,
    Open,
    Toggle,
    Quit,
}

const ITEMS: [Item; 6] = [Item::Status, Item::Separator, Item::Open, Item::Toggle, Item::Separator, Item::Quit];

impl Item {
    fn height(self) -> f32 {
        if self == Item::Separator {
            SEPARATOR
        } else {
            ROW
        }
    }

    fn active(self) -> bool {
        matches!(self, Item::Open | Item::Toggle | Item::Quit)
    }
}

struct Menu {
    hwnd: HWND,
    scale: f32,
    palette: Palette,
    bypass: bool,
    hover: Option<usize>,
    /// The visible surface, without the shadow margin.
    width: f32,
    height: f32,
    at: POINT,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static CLOSED: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn argb(c: Color32) -> u32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

fn gdiplus() -> bool {
    static TOKEN: OnceLock<Option<usize>> = OnceLock::new();
    TOKEN
        .get_or_init(|| {
            let mut token = 0usize;
            let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
            (unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) } == Status(0)).then_some(token)
        })
        .is_some()
}

fn text_of(item: Item, bypass: bool) -> &'static str {
    match item {
        Item::Status => crate::tray::status_text(bypass),
        Item::Open => "Открыть окно",
        Item::Toggle => "Убирать голоса вокруг",
        Item::Quit => "Выход",
        Item::Separator => "",
    }
}

/// GDI+ drawing in device-independent pixels, `s` pixels each.
struct Canvas {
    g: *mut GpGraphics,
    s: f32,
    font: *mut GpFont,
    family: *mut GpFontFamily,
    format: *mut GpStringFormat,
}

impl Canvas {
    unsafe fn new(g: *mut GpGraphics, s: f32) -> Canvas {
        unsafe {
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
            let mut family = std::ptr::null_mut();
            GdipCreateFontFamilyFromName(w!("Segoe UI"), std::ptr::null_mut(), &mut family);
            let mut font = std::ptr::null_mut();
            GdipCreateFont(family, FONT * s, FontStyleRegular.0, UnitPixel, &mut font);
            let mut format = std::ptr::null_mut();
            GdipCreateStringFormat(StringFormatFlagsNoWrap.0, 0, &mut format);
            GdipSetStringFormatLineAlign(format, StringAlignmentCenter);
            Canvas { g, s, font, family, format }
        }
    }

    fn rounded(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
        let (x, y, w, h, d) = (x * self.s, y * self.s, w * self.s, h * self.s, 2.0 * r * self.s);
        let mut path = std::ptr::null_mut();
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
        }
        path
    }

    /// A rounded rectangle filled with a vertical gradient (one colour: `top == bottom`).
    fn fill(&self, (x, y, w, h): (f32, f32, f32, f32), r: f32, top: u32, bottom: u32) {
        let path = self.rounded(x, y, w, h, r);
        let (from, to) = (PointF { X: 0.0, Y: y * self.s - 1.0 }, PointF { X: 0.0, Y: (y + h) * self.s + 1.0 });
        let mut brush = std::ptr::null_mut();
        unsafe {
            GdipCreateLineBrush(&from, &to, top, bottom, WrapModeTileFlipXY, &mut brush);
            GdipFillPath(self.g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
            GdipDeletePath(path);
        }
    }

    fn pen(&self, color: u32, width: f32) -> *mut GpPen {
        let mut pen = std::ptr::null_mut();
        unsafe {
            GdipCreatePen1(color, width * self.s, UnitPixel, &mut pen);
            GdipSetPenStartCap(pen, LineCapRound);
            GdipSetPenEndCap(pen, LineCapRound);
            GdipSetPenLineJoin(pen, LineJoinRound);
        }
        pen
    }

    fn lines(&self, points: &[(f32, f32)], color: u32, width: f32) {
        let points: Vec<PointF> = points.iter().map(|(x, y)| PointF { X: x * self.s, Y: y * self.s }).collect();
        let pen = self.pen(color, width);
        unsafe {
            GdipDrawLines(self.g, pen, points.as_ptr(), points.len() as i32);
            GdipDeletePen(pen);
        }
    }

    fn arc(&self, (cx, cy): (f32, f32), r: f32, start: f32, sweep: f32, color: u32, width: f32) {
        let pen = self.pen(color, width);
        unsafe {
            GdipDrawArc(self.g, pen, (cx - r) * self.s, (cy - r) * self.s, 2.0 * r * self.s, 2.0 * r * self.s, start, sweep);
            GdipDeletePen(pen);
        }
    }

    fn outline(&self, (x, y, w, h): (f32, f32, f32, f32), r: f32, color: u32, width: f32) {
        let path = self.rounded(x, y, w, h, r);
        let pen = self.pen(color, width);
        unsafe {
            GdipDrawPath(self.g, pen, path);
            GdipDeletePen(pen);
            GdipDeletePath(path);
        }
    }

    fn dot(&self, (cx, cy): (f32, f32), r: f32, color: u32) {
        let mut brush = std::ptr::null_mut();
        unsafe {
            GdipCreateSolidFill(color, &mut brush);
            GdipFillEllipse(self.g, brush as *mut GpBrush, (cx - r) * self.s, (cy - r) * self.s, 2.0 * r * self.s, 2.0 * r * self.s);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
    }

    fn text(&self, text: &str, (x, y, w, h): (f32, f32, f32, f32), color: u32) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let rect = RectF { X: x * self.s, Y: y * self.s, Width: w * self.s, Height: h * self.s };
        let mut brush = std::ptr::null_mut();
        unsafe {
            GdipCreateSolidFill(color, &mut brush);
            GdipDrawString(self.g, PCWSTR(wide.as_ptr()), wide.len() as i32, self.font, &rect, self.format, brush as *mut GpBrush);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
    }

    fn measure(&self, text: &str) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = RectF { X: 0.0, Y: 0.0, Width: 4000.0, Height: 200.0 };
        let mut bounds = RectF::default();
        unsafe {
            GdipMeasureString(self.g, PCWSTR(wide.as_ptr()), wide.len() as i32, self.font, &layout, self.format, &mut bounds, std::ptr::null_mut(), std::ptr::null_mut());
        }
        bounds.Width / self.s
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteStringFormat(self.format);
            GdipDeleteFont(self.font);
            GdipDeleteFontFamily(self.family);
            GdipDeleteGraphics(self.g);
        }
    }
}

/// EliteMic's menu glyphs (`widgets::glyph`) in EliteSIP's icon column.
fn glyph(c: &Canvas, item: Item, (x, y): (f32, f32), color: u32) {
    let stroke = 1.6;
    match item {
        Item::Open => {
            c.outline((x - 7.0, y - 6.5, 14.0, 10.0), 2.0, color, stroke);
            c.lines(&[(x, y + 3.5), (x, y + 6.0)], color, stroke);
            c.lines(&[(x - 3.5, y + 6.5), (x + 3.5, y + 6.5)], color, stroke);
        }
        Item::Toggle => {
            c.arc((x, y), 6.0, -55.0, 290.0, color, stroke);
            c.lines(&[(x, y - 7.5), (x, y - 1.0)], color, stroke);
        }
        Item::Quit => {
            c.lines(&[(x + 1.0, y - 6.5), (x - 6.0, y - 6.5), (x - 6.0, y + 6.5), (x + 1.0, y + 6.5)], color, stroke);
            c.lines(&[(x - 2.0, y), (x + 7.0, y)], color, stroke);
            c.lines(&[(x + 4.0, y - 3.0), (x + 7.0, y), (x + 4.0, y + 3.0)], color, stroke);
        }
        Item::Status | Item::Separator => {}
    }
}

/// Draws the menu into a fresh bitmap and hands it to the layered window.
fn paint(menu: &Menu) {
    let s = menu.scale;
    let (wpx, hpx) = (((menu.width + 2.0 * MARGIN) * s).ceil() as i32, ((menu.height + 2.0 * MARGIN) * s).ceil() as i32);
    let p = &menu.palette;
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: wpx, biHeight: -hpx, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut bits = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            return;
        };
        let old = SelectObject(memory, dib.into());
        let mut bitmap = std::ptr::null_mut();
        GdipCreateBitmapFromScan0(wpx, hpx, wpx * 4, PARGB, Some(bits as *const u8), &mut bitmap);
        let mut g = std::ptr::null_mut();
        GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut g);
        {
            let c = Canvas::new(g, s);
            GdipGraphicsClear(g, 0);
            let surface = (MARGIN, MARGIN, menu.width, menu.height);
            // DropShadowEffect BlurRadius 16, ShadowDepth 5, Opacity 0.22, inside the 8 px margin.
            for i in (1..=8).rev() {
                let e = i as f32 * 0.9;
                c.fill((surface.0 - e, surface.1 - e + 3.0, surface.2 + 2.0 * e, surface.3 + 2.0 * e), RADIUS + e, 0x0700_0000, 0x0700_0000);
            }
            c.fill(surface, RADIUS, argb(p.surface[0]), argb(p.surface[1]));
            let inset = RADIUS * 0.55;
            c.lines(&[(surface.0 + inset, surface.1 + 0.5), (surface.0 + surface.2 - inset, surface.1 + 0.5)], argb(p.edge), 1.0);
            let left = MARGIN + PAD;
            let row_width = menu.width - 2.0 * PAD;
            let mut top = MARGIN + PAD;
            for (index, item) in ITEMS.into_iter().enumerate() {
                let h = item.height();
                let mid = top + h / 2.0;
                match item {
                    Item::Separator => c.lines(&[(left + 10.0, mid), (left + row_width - 10.0, mid)], argb(p.line), 1.0),
                    Item::Status => {
                        c.dot((left + 18.5, mid), 4.0, argb(if menu.bypass { p.failure } else { p.status_ok }));
                        c.text(text_of(item, menu.bypass), (left + 36.0, top, row_width - 46.0, h), argb(p.sub));
                    }
                    _ => {
                        if menu.hover == Some(index) {
                            c.fill((left, top, row_width, h), ROW_RADIUS, argb(p.hover[0]), argb(p.hover[1]));
                        }
                        glyph(&c, item, (left + 18.5, mid), argb(p.sub));
                        c.text(text_of(item, menu.bypass), (left + 36.0, top, row_width - 58.0, h), argb(p.ink));
                        if item == Item::Toggle && !menu.bypass {
                            let x = left + row_width - 21.0;
                            c.lines(&[(x - 5.0, mid), (x - 1.5, mid + 3.5), (x + 5.0, mid - 3.5)], argb(p.green), 1.6);
                        }
                    }
                }
                top += h;
            }
        }
        GdipDisposeImage(bitmap as *mut GpImage);
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        let size = SIZE { cx: wpx, cy: hpx };
        let _ = UpdateLayeredWindow(menu.hwnd, Some(screen), Some(&menu.at), Some(&size), Some(memory), Some(&POINT::default()), Default::default(), Some(&blend), ULW_ALPHA);
        SelectObject(memory, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
    }
}

/// The row under a point in window pixels.
fn hit(menu: &Menu, x: i32, y: i32) -> Option<usize> {
    let (x, y) = (x as f32 / menu.scale, y as f32 / menu.scale);
    if x < MARGIN + PAD || x > MARGIN + menu.width - PAD {
        return None;
    }
    let mut top = MARGIN + PAD;
    for (index, item) in ITEMS.into_iter().enumerate() {
        if (top..top + item.height()).contains(&y) {
            return item.active().then_some(index);
        }
        top += item.height();
    }
    None
}

fn with_menu<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    MENU.with(|m| m.try_borrow_mut().ok().and_then(|mut m| m.as_mut().map(f)))
}

fn set_hover(hover: Option<usize>) {
    with_menu(|menu| {
        if menu.hover != hover {
            menu.hover = hover;
            paint(menu);
        }
    });
}

fn step(forward: bool) {
    let active: Vec<usize> = ITEMS.iter().enumerate().filter(|(_, i)| i.active()).map(|(n, _)| n).collect();
    let next = with_menu(|menu| {
        let at = menu.hover.and_then(|h| active.iter().position(|a| *a == h));
        let n = active.len();
        active[match (at, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        }]
    });
    if next.is_some() {
        set_hover(next);
    }
}

fn close() {
    if let Some(hwnd) = MENU.with(|m| m.try_borrow().ok().and_then(|m| m.as_ref().map(|m| m.hwnd))) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn activate(index: usize) {
    let bypass = with_menu(|m| m.bypass).unwrap_or(false);
    close();
    match ITEMS[index] {
        Item::Open => crate::tray::open_window(),
        Item::Toggle => crate::tray::set_bypass(!bypass),
        Item::Quit => crate::tray::quit_everything(),
        Item::Status | Item::Separator => {}
    }
}

extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let point = || (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    match message {
        WM_MOUSEMOVE => {
            let (x, y) = point();
            set_hover(with_menu(|m| hit(m, x, y)).flatten());
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
        }
        WM_MOUSELEAVE => set_hover(None),
        WM_LBUTTONUP => {
            let (x, y) = point();
            if let Some(index) = with_menu(|m| hit(m, x, y)).flatten() {
                activate(index);
            }
        }
        WM_KEYDOWN => match VIRTUAL_KEY(wparam.0 as u16) {
            VK_ESCAPE => close(),
            VK_DOWN | VK_TAB => step(true),
            VK_UP => step(false),
            VK_RETURN | VK_SPACE => {
                if let Some(index) = with_menu(|m| m.hover).flatten() {
                    activate(index);
                }
            }
            _ => {}
        },
        // A click anywhere else, Alt+Tab, the Start menu: the menu goes, like a real one.
        WM_ACTIVATE if (wparam.0 & 0xffff) as u32 == WA_INACTIVE => close(),
        WM_DESTROY => {
            MENU.with(|m| m.borrow_mut().take());
            CLOSED.set(Some(Instant::now()));
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Right click on the icon: opens the menu at the pointer, or leaves it closed when it was
/// open (that click on the icon has just taken its focus away and closed it).
pub fn toggle(bypass: bool) {
    if MENU.with(|m| m.borrow().is_some()) {
        close();
        return;
    }
    if CLOSED.get().is_some_and(|at| at.elapsed() < Duration::from_millis(300)) || !gdiplus() {
        return;
    }
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        static REGISTERED: OnceLock<()> = OnceLock::new();
        REGISTERED.get_or_init(|| {
            let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
            RegisterClassW(&class);
        });
        let mut pointer = POINT::default();
        let _ = GetCursorPos(&mut pointer);
        let monitor = MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST);
        let (mut dpi, mut unused) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
        let scale = dpi as f32 / 96.0;
        // The status line is the longest and changes with the state, so the width is measured.
        let longest = {
            let mut bitmap = std::ptr::null_mut();
            GdipCreateBitmapFromScan0(1, 1, 4, PARGB, None, &mut bitmap);
            let mut g = std::ptr::null_mut();
            GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut g);
            let canvas = Canvas::new(g, scale);
            let width = [Item::Status, Item::Open, Item::Toggle, Item::Quit].into_iter().map(|i| canvas.measure(text_of(i, bypass))).fold(0.0, f32::max);
            drop(canvas);
            GdipDisposeImage(bitmap as *mut GpImage);
            width
        };
        let width = 2.0 * PAD + MIN_ROW_WIDTH.max(36.0 + longest + 32.0);
        let height = 2.0 * PAD + ITEMS.iter().map(|i| i.height()).sum::<f32>();
        let area = crate::shell_win::work_area_of(monitor).unwrap_or((0, 0, 1920, 1040));
        let surface = ((width * scale).ceil() as i32, (height * scale).ceil() as i32);
        let corner = crate::shell_win::menu_corner(area, surface, (pointer.x, pointer.y));
        let margin = (MARGIN * scale).round() as i32;
        let at = POINT { x: corner.0 - margin, y: corner.1 - margin };
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("EliteMic menu"),
            WS_POPUP,
            at.x,
            at.y,
            surface.0 + 2 * margin,
            surface.1 + 2 * margin,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return;
        };
        let menu = Menu { hwnd, scale, palette: crate::app::palette_for(Settings::load().theme), bypass, hover: None, width, height, at };
        paint(&menu);
        MENU.with(|m| *m.borrow_mut() = Some(menu));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}
