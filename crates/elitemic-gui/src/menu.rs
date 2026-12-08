//! `elitemic-gui --menu X Y`: the tray menu, a borderless popup in the window's look and theme
//! (Linux EliteSIP `Shell/TrayMenuWindow.cs`). Opened by the tray on a right click at the
//! pointer, closed by a click elsewhere, Escape, or a second right click on the icon.

use std::rc::Rc;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use eframe::egui::X11WindowType;
use eframe::egui::{self, vec2, Color32, CornerRadius, Frame, Key, Margin, Pos2, RichText, Stroke, Ui, ViewportBuilder, ViewportCommand};
use elitemic_host::link::Link;
use elitemic_host::settings::Settings;

#[cfg(target_os = "linux")]
use crate::instance::{self, Role};
use crate::theme::{bold, Theme};
use crate::tray;
use crate::widgets::{menu_row, separator, Glyph};
use crate::{app, fonts};

pub const WIDTH: f32 = 260.0;
/// Around the frame, for its shadow.
const OUTSET: f32 = 6.0;

pub fn viewport(x: f32, y: f32) -> ViewportBuilder {
    let builder = ViewportBuilder::default()
        .with_title(MENU_TITLE)
        .with_app_id("elitemic-menu")
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_taskbar(false)
        .with_always_on_top()
        .with_inner_size([WIDTH, 170.0])
        .with_position([x, y]);
    #[cfg(target_os = "linux")]
    let builder = builder.with_window_type(X11WindowType::PopupMenu);
    builder
}

#[cfg(target_os = "linux")]
const MENU_TITLE: &str = "EliteMic";
/// The tray finds the open menu by this title to close it on a second right click.
#[cfg(windows)]
const MENU_TITLE: &str = tray::MENU_TITLE;

pub struct Menu {
    theme: Rc<Theme>,
    anchor: Pos2,
    bypass: bool,
    placed: bool,
    focused_once: bool,
    opened: Instant,
}

impl Menu {
    pub fn new(cc: &eframe::CreationContext<'_>, anchor: Pos2) -> Self {
        fonts::install(&cc.egui_ctx);
        let settings = Settings::load();
        let theme = Rc::new(app::make_theme(&cc.egui_ctx, app::palette_for(settings.theme)));
        #[cfg(target_os = "linux")]
        {
            let ctx = cc.egui_ctx.clone();
            let claimed = instance::claim(Role::Menu, move |message| {
                if message == "close" {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    ctx.request_repaint();
                }
            });
            if claimed.is_none() {
                std::process::exit(0);
            }
        }
        #[cfg(windows)]
        if !tray::claim_menu() {
            std::process::exit(0);
        }
        let bypass = Link::open().map_or(settings.bypass, |l| l.bypass());
        Self { theme, anchor, bypass, placed: false, focused_once: false, opened: Instant::now() }
    }

    fn rows(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let t = self.theme.clone();
        let p = t.p;
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(9.0);
            let color = if self.bypass { p.failure } else { p.status_ok };
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 18.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, color);
            ui.label(RichText::new(tray::status_text(self.bypass)).font(bold(12.0)).color(p.sub));
        });
        ui.add_space(2.0);
        separator(ui, &t);
        let close = |ctx: &egui::Context| ctx.send_viewport_cmd(ViewportCommand::Close);
        if menu_row(ui, &t, Glyph::Window, "Открыть окно", None).clicked() {
            tray::open_window();
            close(ctx);
        }
        if menu_row(ui, &t, Glyph::Power, "Убирать голоса вокруг", Some(!self.bypass)).clicked() {
            self.bypass = !self.bypass;
            tray::set_bypass(self.bypass);
            close(ctx);
        }
        separator(ui, &t);
        if menu_row(ui, &t, Glyph::Quit, "Выход", None).clicked() {
            tray::quit_everything();
            close(ctx);
        }
    }

    /// The anchor is the pointer on the panel: open above it on a bottom panel, below on a top
    /// one, and keep the menu on the monitor.
    fn place(&mut self, ctx: &egui::Context, height: f32) {
        let Some(monitor) = ctx.input(|i| i.viewport().monitor_size) else { return };
        let size = vec2(WIDTH, height);
        let x = self.anchor.x.min(monitor.x - size.x).max(0.0);
        let y = if self.anchor.y + size.y > monitor.y { (self.anchor.y - size.y).max(0.0) } else { self.anchor.y };
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(x, y)));
        self.placed = true;
    }
}

impl eframe::App for Menu {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let t = self.theme.clone();
        let p = t.p;
        let mut height = 0.0;
        egui::CentralPanel::default().frame(Frame::new().fill(Color32::TRANSPARENT).inner_margin(Margin::same(OUTSET as i8))).show(ui, |ui| {
            let frame = Frame::new()
                .fill(p.surface[1])
                .stroke(Stroke::new(1.0, p.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(6))
                .shadow(egui::Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(0x38) });
            let inner = frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.rows(ui, &ctx);
            });
            height = inner.response.rect.height() + 2.0 * OUTSET;
        });
        if ctx.input(|i| i.viewport().inner_rect).is_some_and(|r| (r.height() - height).abs() > 1.0) {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, height)));
        }
        if !self.placed {
            self.place(&ctx, height);
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        // A click anywhere else takes the focus away: that closes the menu, like a real one.
        let focused = ctx.input(|i| i.viewport().focused);
        if focused == Some(true) {
            self.focused_once = true;
        }
        let lost = (self.focused_once && focused == Some(false)) || (!self.focused_once && self.opened.elapsed() > Duration::from_secs(10));
        if lost || ctx.input(|i| i.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}
