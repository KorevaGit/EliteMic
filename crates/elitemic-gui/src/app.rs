use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, StrokeKind, Ui, ViewportCommand};
use elitemic_dsp::Params;
use elitemic_host::link::{Sample, Snapshot};
use elitemic_host::settings::{Settings, ThemeChoice};
use elitemic_host::mic::{MicState, Status};

use crate::backend::{Backend, Reply, Request};
use crate::meter::{self, Strip, KEEP_FRAMES};
use crate::theme::{bold, body, Palette, Theme, DARK, LIGHT};
use crate::widgets::{button, caption, caption_button, card, choice, icon_button, slider, switch, Glyph};
use crate::{brand, fonts};

pub struct Options {
    pub demo: Option<PathBuf>,
    pub screenshot: Option<PathBuf>,
    pub after: f32,
    pub tuning: bool,
    pub palette: Option<Palette>,
    /// Started by an old window after an update: take over from it.
    pub replace: bool,
}

/// What differs between the platforms: on Linux the window creates the virtual microphone
/// itself; on Windows installing the filter needs a UAC prompt, so it waits for a click.
#[cfg(unix)]
mod text {
    pub const AUTO_START: bool = true;
    pub const NO_AUDIO: &str = "Нет звукового сервера";
    pub const START_FAILED: &str = "Микрофон EliteMic не создан";
    pub const NOT_DEFAULT: &str = "Тренажёр пишет не через EliteMic";
    pub const MAKE_DEFAULT: &str = "Сделать EliteMic микрофоном по умолчанию";
}

#[cfg(windows)]
mod text {
    pub const AUTO_START: bool = false;
    pub const NO_AUDIO: &str = "Нет доступа к звуку";
    pub const START_FAILED: &str = "EliteMic не подключён";
    pub const NOT_DEFAULT: &str = "Тренажёр пишет с другого микрофона";
    pub const MAKE_DEFAULT: &str = "Сделать эту гарнитуру микрофоном по умолчанию";
}

pub const WIDTH: f32 = 360.0;
const CAPTION: f32 = 32.0;
pub const SETTINGS_TITLE: &str = "EliteMic — настройки";

/// Windows shows the settings in a window of their own: under the main card they made the
/// window taller than a small screen, and its bottom went behind the taskbar. Linux keeps
/// them in the main window.
fn settings_in_window() -> bool {
    cfg!(windows)
}

/// The window draws its own caption on Linux, like EliteSIP (`Theme/DrawnCaption.cs`);
/// `ELITEMIC_SYSTEM_FRAME=1` gives the desktop's frame back. Windows keeps the system frame.
pub fn drawn_caption() -> bool {
    cfg!(unix) && std::env::var("ELITEMIC_SYSTEM_FRAME").as_deref() != Ok("1")
}
const MARGIN: f32 = 14.0;
const REFRESH: Duration = Duration::from_secs(3);
const IDLE_AFTER: Duration = Duration::from_millis(1500);

pub struct App {
    options: Options,
    theme: Option<Rc<Theme>>,
    backend: Backend,
    status: Option<Result<Status, String>>,
    start_error: Option<String>,
    settings: Settings,
    history: VecDeque<Sample>,
    next_frame: u64,
    last_audio: Option<Instant>,
    snapshot: Option<Snapshot>,
    tuning: bool,
    started_mic: bool,
    synced: bool,
    busy: bool,
    last_refresh: Instant,
    opened: Instant,
    shot_taken: Arc<AtomicBool>,
    shot_requested: bool,
    /// `None` where login start is not offered (Windows, until it has a tray).
    autostart: Option<bool>,
    /// When "Проверить обновления" was pressed; the status is awaited until it is newer.
    update_asked: Option<std::time::SystemTime>,
    update_status: Option<String>,
    update_polled: Instant,
    #[cfg(windows)]
    replaced_checked: Instant,
    /// The height last asked of the window.
    sized: Option<f32>,
    /// The same for the settings window, and where it opens (next to the main window).
    settings_sized: Option<f32>,
    settings_at: Option<egui::Pos2>,
    /// Frames left in which the windows are checked against the taskbar and the theme.
    #[cfg(windows)]
    settle: u8,
    /// OpenGL driver, for the diagnostic report.
    #[cfg(windows)]
    renderer: String,
    #[cfg(windows)]
    logs: Option<std::sync::mpsc::Receiver<Result<PathBuf, String>>>,
    #[cfg(windows)]
    logs_status: Option<String>,
}

/// Windows' "app mode" (Settings → Personalization → Colors), so the window matches.
#[cfg(windows)]
fn desktop_palette() -> Palette {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "AppsUseLightTheme"])
        .creation_flags(0x0800_0000)
        .output();
    let light = out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().last() == Some("0x1"));
    if light {
        LIGHT
    } else {
        DARK
    }
}

/// Mint's own light or dark setting, so the window matches the desktop.
#[cfg(unix)]
fn desktop_palette() -> Palette {
    let query = |schema: &str, key: &str| {
        std::process::Command::new("gsettings").args(["get", schema, key]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase())
    };
    let dark = query("org.cinnamon.desktop.interface", "gtk-theme")
        .filter(|t| !t.trim().is_empty())
        .or_else(|| query("org.gnome.desktop.interface", "color-scheme"))
        .or_else(|| query("org.gnome.desktop.interface", "gtk-theme"))
        .is_none_or(|t| t.contains("dark"));
    if dark {
        DARK
    } else {
        LIGHT
    }
}

pub fn palette_for(choice: ThemeChoice) -> Palette {
    match choice {
        ThemeChoice::Light => LIGHT,
        ThemeChoice::Dark => DARK,
        ThemeChoice::Auto => desktop_palette(),
    }
}

fn palette(options: &Options, choice: ThemeChoice) -> Palette {
    options.palette.unwrap_or_else(|| if options.demo.is_some() && choice == ThemeChoice::Auto { DARK } else { palette_for(choice) })
}

pub fn make_theme(ctx: &egui::Context, palette: Palette) -> Theme {
    ctx.set_theme(if palette.dark { egui::Theme::Dark } else { egui::Theme::Light });
    Theme::new(ctx, palette)
}

/// The OpenGL driver the window runs on; broken drawing is usually the driver's.
#[cfg(windows)]
fn renderer(cc: &eframe::CreationContext<'_>) -> String {
    use eframe::glow::{self, HasContext};
    match &cc.gl {
        Some(gl) => unsafe { format!("{} | {} | {}", gl.get_parameter_string(glow::VENDOR), gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VERSION)) },
        None => "no OpenGL context".into(),
    }
}

fn db(v: f32) -> String {
    let rounded = v.round() as i32;
    if rounded < 0 {
        format!("−{}", -rounded)
    } else {
        rounded.to_string()
    }
}

fn decimal(v: f32, digits: usize) -> String {
    format!("{v:.digits$}").replace('.', ",")
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, options: Options) -> Self {
        fonts::install(&cc.egui_ctx);
        let settings = if options.demo.is_some() { Settings::default() } else { Settings::load() };
        let theme = Rc::new(make_theme(&cc.egui_ctx, palette(&options, settings.theme)));
        #[cfg(target_os = "linux")]
        if options.demo.is_none() && options.screenshot.is_none() {
            let ctx = cc.egui_ctx.clone();
            crate::instance::claim(crate::instance::Role::Window, move |message| {
                match message {
                    "show" => {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                    "quit" => ctx.send_viewport_cmd(ViewportCommand::Close),
                    _ => {}
                }
                ctx.request_repaint();
            });
            crate::tray::spawn();
        }
        #[cfg(windows)]
        if options.demo.is_none() && options.screenshot.is_none() {
            crate::tray::spawn();
        }
        let mut backend = match &options.demo {
            Some(wav) => Backend::demo(&cc.egui_ctx, wav).unwrap_or_else(|e| panic!("demo: {e:#}")),
            None => Backend::live(&cc.egui_ctx),
        };
        backend.send(Request::Refresh);
        let autostart = cfg!(target_os = "linux").then(|| options.demo.is_none() && elitemic_host::autostart::is_enabled());
        Self {
            update_asked: None,
            update_status: None,
            update_polled: Instant::now() - REFRESH,
            #[cfg(windows)]
            replaced_checked: Instant::now(),
            sized: None,
            settings_sized: None,
            settings_at: None,
            #[cfg(windows)]
            settle: 30,
            #[cfg(windows)]
            renderer: renderer(cc),
            #[cfg(windows)]
            logs: None,
            #[cfg(windows)]
            logs_status: None,
            autostart,
            tuning: options.tuning,
            options,
            theme: Some(theme),
            backend,
            status: None,
            start_error: None,
            settings,
            history: VecDeque::with_capacity(KEEP_FRAMES),
            next_frame: 0,
            last_audio: None,
            snapshot: None,
            started_mic: false,
            synced: false,
            busy: true,
            last_refresh: Instant::now(),
            opened: Instant::now(),
            shot_taken: Arc::new(AtomicBool::new(false)),
            shot_requested: false,
        }
    }

    fn start_mic(&mut self) {
        self.busy = true;
        self.started_mic = true;
        self.backend.send(Request::Start { source: self.settings.source.clone(), params: self.settings.params, make_default: true });
    }

    fn save(&self) {
        if self.options.demo.is_none() {
            let _ = self.settings.save();
        }
    }

    fn poll(&mut self) {
        for reply in self.backend.replies() {
            match reply {
                Reply::Failed(error) => self.start_error = Some(error),
                Reply::Status(status) => {
                    self.busy = false;
                    if let Ok(s) = &status {
                        if s.state == MicState::On {
                            self.start_error = None;
                        } else if !self.started_mic && text::AUTO_START {
                            self.status = Some(status);
                            self.start_mic();
                            continue;
                        }
                    }
                    self.status = Some(status);
                }
            }
        }
        let on = matches!(&self.status, Some(Ok(s)) if s.state == MicState::On);
        let target = match &self.status {
            Some(Ok(s)) if on => Some(s.master.clone().unwrap_or_default()),
            _ => None,
        };
        self.backend.ensure_link();
        if self.last_refresh.elapsed() >= REFRESH && !self.busy {
            self.last_refresh = Instant::now();
            self.backend.keep_alive(target.as_deref());
            self.backend.send(Request::Refresh);
        }
        if on && !self.synced {
            self.backend.keep_alive(target.as_deref());
            if let Some(link) = &self.backend.link {
                link.send_params(&self.settings.params);
                link.set_bypass(self.settings.bypass);
                self.synced = true;
            }
        }
        // The tray flips the same switch; it saves the setting itself.
        if let Some(link) = self.backend.link.as_ref().filter(|_| self.synced) {
            self.settings.bypass = link.bypass();
        }
        if let Some(link) = &self.backend.link {
            let mut fresh = Vec::new();
            let next = link.history_since(self.next_frame, &mut fresh);
            if next != self.next_frame {
                self.last_audio = Some(Instant::now());
                self.snapshot = Some(link.snapshot());
            }
            self.next_frame = next;
            self.history.extend(fresh);
            while self.history.len() > KEEP_FRAMES {
                self.history.pop_front();
            }
        }
    }

    fn live(&self) -> bool {
        self.last_audio.is_some_and(|t| t.elapsed() < IDLE_AFTER)
    }

    /// Crown, name, minimize and close; dragging it moves the window (the WM does the move).
    fn caption(&mut self, ui: &mut Ui, t: &Theme) {
        let p = t.p;
        let ctx = ui.ctx().clone();
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(WIDTH, CAPTION));
        let drag = ui.interact(rect, egui::Id::unique("elitemic-caption"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let crown = egui::Rect::from_min_size(egui::pos2(9.0, (CAPTION - 15.0) / 2.0), vec2(15.0, 15.0));
        brand::paint(ui.painter(), crown, p.ink);
        ui.painter().text(egui::pos2(crown.right() + 7.0, CAPTION / 2.0), egui::Align2::LEFT_CENTER, "EliteMic", bold(14.0), p.ink);
        let buttons = egui::Rect::from_min_max(egui::pos2(WIDTH - 2.0 * 38.0, 0.0), egui::pos2(WIDTH, CAPTION));
        // A child that the panel does not allocate: the buttons reach the window edge, past
        // the content margin, without widening the content.
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(buttons).layout(Layout::left_to_right(Align::Center)));
        row.spacing_mut().item_spacing.x = 0.0;
        if caption_button(&mut row, t, Glyph::Minimize, "Свернуть").clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if caption_button(&mut row, t, Glyph::Close, "Закрыть (EliteMic останется в трее)").clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn header(&mut self, ui: &mut Ui, t: &Theme) {
        let p = t.p;
        ui.horizontal(|ui| {
            if drawn_caption() {
                ui.label(RichText::new("Убирать голоса вокруг").font(body(13.0)).color(p.ink));
            } else {
                let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                brand::paint(ui.painter(), rect, p.champagne);
                ui.label(RichText::new("EliteMic").font(bold(15.0)).color(p.ink));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut on = !self.settings.bypass;
                let enabled = matches!(&self.status, Some(Ok(s)) if s.state == MicState::On);
                let response = ui.add_enabled_ui(enabled, |ui| switch(ui, t, &mut on, "Убирать голоса вокруг")).inner;
                if response.on_hover_text("Убирать голоса вокруг").changed() {
                    self.settings.bypass = !on;
                    if let Some(link) = &self.backend.link {
                        link.set_bypass(self.settings.bypass);
                    }
                    self.save();
                }
            });
        });
    }

    fn state_word(&self, p: &Palette) -> (Color32, &'static str) {
        let speaker = self.snapshot.and_then(|s| s.speaker_db);
        match &self.status {
            None => (p.faint, "Подключение"),
            Some(Err(_)) => (p.failure, "Нет звукового сервера"),
            Some(Ok(_)) if self.start_error.is_some() => (p.failure, "Ошибка"),
            Some(Ok(s)) if s.state != MicState::On && (text::AUTO_START || self.busy) => (p.status_wait, "Запуск"),
            Some(Ok(s)) if s.state != MicState::On => (p.faint, "Не подключён"),
            #[cfg(windows)]
            Some(Ok(s)) if s.master_not_loaded() => (p.failure, "Фильтр не загружен"),
            Some(Ok(_)) if self.settings.bypass => (p.faint, "Выключено"),
            Some(Ok(_)) if !self.live() => (p.status_wait, "Нет сигнала"),
            Some(Ok(_)) if speaker.is_none() => (p.status_wait, "Запоминаю голос"),
            Some(Ok(_)) => (p.status_ok, "Работает"),
        }
    }

    fn main_card(&mut self, ui: &mut Ui, t: &Theme, status: Option<&Status>) {
        let p = t.p;
        card(ui, t, |ui| {
            let snapshot = self.snapshot.filter(|_| self.live());
            meter::strip(
                ui,
                t,
                &Strip {
                    history: &self.history,
                    speaker_db: snapshot.and_then(|s| s.speaker_db),
                    threshold_db: snapshot.map_or(-45.0, |s| s.threshold_db),
                    bypass: self.settings.bypass,
                    live: self.live(),
                    state: self.state_word(&p),
                },
            )
            .on_hover_text("Зелёное попадает в запись, серое приглушено.\n«вы» — уровень вашего голоса, всё ниже «порога» считается чужим.");
            ui.add_space(8.0);
            let Some(status) = status else { return };
            ui.horizontal(|ui| {
                let current = status.master.clone().or_else(|| self.settings.source.clone());
                let name_of = |name: &str| status.microphones.iter().find(|m| m.name == name).map_or(name.to_string(), |m| m.description.clone());
                let mut chosen = None;
                let combo_width = ui.available_width() - 2.0 * (30.0 + ui.spacing().item_spacing.x);
                let selected = current.as_deref().map(name_of).unwrap_or_else(|| "Микрофон не выбран".into());
                let combo_size = vec2(combo_width, ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(combo_size, Layout::left_to_right(Align::Center), |ui| {
                    egui::ComboBox::from_id_salt("microphone")
                        .width(combo_width)
                        .truncate()
                        .selected_text(&selected)
                        .show_ui(ui, |ui| {
                            for mic in &status.microphones {
                                if ui.selectable_label(current.as_deref() == Some(mic.name.as_str()), &mic.description).clicked() {
                                    chosen = Some(mic.name.clone());
                                }
                            }
                        })
                        .response
                        .on_hover_text(selected);
                });
                if let Some(name) = chosen.filter(|n| current.as_deref() != Some(n.as_str())) {
                    self.settings.source = Some(name);
                    self.save();
                    self.start_mic();
                }
                if icon_button(ui, t, Glyph::Reset, false, "Запомнить голос заново")
                    .on_hover_text("Запомнить голос заново — если гарнитуру надел другой человек")
                    .clicked()
                {
                    if let Some(link) = &self.backend.link {
                        link.request_reset();
                    }
                }
                if icon_button(ui, t, Glyph::Tune, self.tuning, "Настройки").on_hover_text("Настройки").clicked() {
                    self.tuning = !self.tuning;
                    self.settings_at = None;
                    self.settings_sized = None;
                    #[cfg(windows)]
                    {
                        self.settle = 30;
                    }
                }
            });
            if !status.is_default() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 20.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 4.0, p.warning);
                    ui.label(RichText::new(text::NOT_DEFAULT).font(body(12.0)).color(p.warning));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, t, "Исправить").on_hover_text(text::MAKE_DEFAULT).clicked() {
                            self.busy = true;
                            self.backend.send(Request::MakeDefault);
                        }
                    });
                });
            }
        });
    }

    fn tuning(&mut self, ui: &mut Ui, t: &Theme) {
        let p = t.p;
        if !settings_in_window() {
            ui.add_space(8.0);
        }
        card(ui, t, |ui| {
            let mut params = self.settings.params;
            let mut changed = false;
            let mut commit = false;
            let mut vad = params.vad_threshold * 100.0;
            type Field<'a> = (&'a str, &'a mut f32, std::ops::RangeInclusive<f32>, f32, fn(f32) -> String, &'a str);
            let fields: [Field; 6] = [
                ("Запас", &mut params.margin_db, 0.0..=30.0, 1.0, |v| format!("{} дБ", db(v)),
                    "Насколько тише вашего голоса может быть звук и всё равно пройти.\nМеньше — строже к соседям, но тихие слоги могут пропадать."),
                ("Глубина", &mut params.attenuation_db, 10.0..=80.0, 1.0, |v| format!("{} дБ", db(v)), "Насколько приглушать то, что не прошло."),
                ("Удержание", &mut params.hold_ms, 0.0..=600.0, 10.0, |v| format!("{} мс", v.round()),
                    "Сколько держать запись открытой после ваших слов, чтобы не обрезать окончания."),
                ("Тишина", &mut params.floor_db, -70.0..=-20.0, 1.0, |v| format!("{} дБ", db(v)), "Звук тише этого уровня не считается речью."),
                ("Речь", &mut vad, 10.0..=90.0, 5.0, |v| format!("{} %", v.round()), "Насколько звук должен быть похож на речь, чтобы пройти."),
                ("Привыкание", &mut params.recovery_db_per_s, 0.0..=0.8, 0.05, |v| format!("{} дБ/с", decimal(v, 2)),
                    "Как быстро EliteMic подстраивается, если вы стали говорить тише.\nБыстрее — сосед может пройти раньше."),
            ];
            for (label, value, range, step, shown, hint) in fields {
                ui.horizontal(|ui| {
                    let (rect, response) = ui.allocate_exact_size(vec2(84.0, 24.0), Sense::hover());
                    ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, label, body(12.5), p.ink);
                    response.on_hover_text(hint);
                    let width = ui.available_width() - 64.0 - ui.spacing().item_spacing.x;
                    let response = slider(ui, t, width, value, range, step, label).on_hover_text(hint);
                    changed |= response.changed();
                    commit |= response.drag_stopped() || (response.changed() && !response.dragged());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(shown(*value)).font(body(12.0)).color(p.sub));
                    });
                });
            }
            params.vad_threshold = vad / 100.0;
            if changed {
                self.settings.params = params;
                if let Some(link) = &self.backend.link {
                    link.send_params(&params);
                }
            }
            if commit {
                self.save();
            }
            ui.add_space(4.0);
            ui.add_enabled_ui(self.settings.params != Params::default(), |ui| {
                if button(ui, t, "Как было").on_hover_text("Вернуть настройки по умолчанию").clicked() {
                    self.settings.params = Params::default();
                    if let Some(link) = &self.backend.link {
                        link.send_params(&self.settings.params);
                    }
                    self.save();
                }
            });
        });
        ui.add_space(8.0);
        card(ui, t, |ui| self.preferences(ui, t));
    }

    fn preferences(&mut self, ui: &mut Ui, t: &Theme) {
        let p = t.p;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(84.0, 26.0), Sense::hover());
            ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, "Тема", body(12.5), p.ink);
            let gap = ui.spacing().item_spacing.x;
            let width = ((ui.available_width() - 2.0 * gap) / 3.0).floor();
            let options = [("Авто", "Как в системе"), ("Светлая", "Светлая тема"), ("Тёмная", "Тёмная тема")];
            for (option, (label, hint)) in ThemeChoice::ALL.into_iter().zip(options) {
                if choice(ui, t, label, width, self.settings.theme == option).on_hover_text(hint).clicked() && self.settings.theme != option {
                    self.settings.theme = option;
                    self.save();
                    self.theme = Some(Rc::new(make_theme(ui.ctx(), palette(&self.options, option))));
                    #[cfg(windows)]
                    {
                        self.settle = 30;
                    }
                }
            }
        });
        self.updates(ui, t);
        #[cfg(windows)]
        self.logs(ui, t);
        if let Some(mut on) = self.autostart {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Запускать при входе в систему").font(body(12.5)).color(p.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let hint = "При входе EliteMic сам создаёт микрофон и ждёт в трее";
                    if switch(ui, t, &mut on, "Запускать при входе в систему").on_hover_text(hint).changed() {
                        if self.options.demo.is_some() {
                            self.autostart = Some(on);
                        } else if elitemic_host::autostart::set_enabled(on).is_ok() {
                            self.autostart = Some(elitemic_host::autostart::is_enabled());
                        }
                    }
                });
            });
        }
    }

    /// Version and the channel, as in EliteSIP and EliteRec settings: the button wakes the
    /// updater service, its answer appears under it.
    fn updates(&mut self, ui: &mut Ui, t: &Theme) {
        use elitemic_host::update;
        let p = t.p;
        let available = self.options.demo.is_none() && update::is_available();
        if self.update_polled.elapsed() >= REFRESH {
            self.update_polled = Instant::now();
            let status = update::status();
            let fresh = |at: std::time::SystemTime| self.update_asked.is_none_or(|asked| at >= asked);
            match status {
                Some((line, at)) if fresh(at) => {
                    self.update_asked = None;
                    self.update_status = Some(line);
                }
                Some((line, _)) if self.update_asked.is_some_and(|a| a.elapsed().is_ok_and(|e| e > Duration::from_secs(90))) => {
                    self.update_asked = None;
                    self.update_status = Some(format!("служба обновлений не ответила; последняя проверка: {line}"));
                }
                Some((line, _)) if self.update_status.is_none() => self.update_status = Some(line),
                _ => {}
            }
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Версия {}", env!("CARGO_PKG_VERSION"))).font(body(12.5)).color(p.ink));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let waiting = self.update_asked.is_some();
                let label = if waiting { "Проверяю…" } else { "Проверить обновления" };
                let hint = if available { "Спросить канал обновлений EliteSIP сейчас, не дожидаясь проверки по расписанию" } else { "Обновления приходят только в установленную программу" };
                if ui.add_enabled_ui(available && !waiting, |ui| button(ui, t, label)).inner.on_hover_text(hint).clicked() && update::request_check() {
                    self.update_asked = Some(std::time::SystemTime::now());
                    self.update_polled = Instant::now();
                }
            });
        });
        if let Some(line) = self.update_status.as_ref().filter(|_| available) {
            caption(ui, p.faint, line);
        }
    }

    /// What the report says about the window itself.
    #[cfg(windows)]
    fn window_facts(&self, ctx: &egui::Context) -> String {
        let view = ctx.input(|i| i.viewport().clone());
        format!(
            "renderer: {}
scale: {} (native {:?}, zoom {})
monitor: {:?}
inner: {:?}
outer: {:?}
theme: {:?}, dark {}",
            self.renderer,
            ctx.pixels_per_point(),
            view.native_pixels_per_point,
            ctx.zoom_factor(),
            view.monitor_size,
            view.inner_rect,
            view.outer_rect,
            self.settings.theme,
            self.theme.as_ref().is_some_and(|t| t.p.dark),
        )
    }

    /// "Собрать журналы": one file on the desktop with everything support needs.
    #[cfg(windows)]
    fn logs(&mut self, ui: &mut Ui, t: &Theme) {
        let p = t.p;
        if let Some(done) = self.logs.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.logs = None;
            self.logs_status = Some(match done {
                Ok(path) => format!("Сохранено: {} — отправьте этот файл в поддержку", path.display()),
                Err(error) => format!("Не удалось собрать журналы: {error}"),
            });
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Журналы для поддержки").font(body(12.5)).color(p.ink));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let waiting = self.logs.is_some();
                let label = if waiting { "Собираю…" } else { "Собрать журналы" };
                let hint = "Сохранить на рабочий стол файл со сведениями о Windows, микрофонах и работе фильтра";
                let enabled = self.options.demo.is_none() && !waiting;
                if ui.add_enabled_ui(enabled, |ui| button(ui, t, label)).inner.on_hover_text(hint).clicked() {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let (ctx, facts) = (ui.ctx().clone(), self.window_facts(ui.ctx()));
                    std::thread::spawn(move || {
                        let saved = elitemic_host::mic::save_report(&facts).map_err(|e| format!("{e:#}"));
                        if let Ok(path) = &saved {
                            elitemic_host::mic::reveal(path);
                        }
                        let _ = tx.send(saved);
                        ctx.request_repaint();
                    });
                    self.logs = Some(rx);
                    self.logs_status = None;
                }
            });
        });
        if let Some(line) = &self.logs_status {
            caption(ui, p.faint, line);
        }
    }

    /// The settings as a window of their own (Windows), sized to their content and never
    /// taller than the screen.
    fn settings_window(&mut self, ctx: &egui::Context, t: &Theme) {
        let p = t.p;
        let limit = ctx.input(|i| i.viewport().monitor_size).map_or(640.0, |m| (m.y - 120.0).max(280.0));
        let mut builder = egui::ViewportBuilder::default()
            .with_title(SETTINGS_TITLE)
            .with_inner_size([WIDTH, self.settings_sized.unwrap_or(480.0).min(limit)])
            .with_resizable(false)
            .with_minimize_button(false)
            .with_maximize_button(false)
            .with_icon(Arc::new(egui::IconData { rgba: brand::icon_rgba(64), width: 64, height: 64 }));
        // Opens next to the main window; Windows then keeps it on the screen.
        if self.settings_at.is_none() {
            self.settings_at = ctx.input(|i| i.viewport().outer_rect).map(|r| egui::pos2(r.right() + 8.0, r.top()));
        }
        if let Some(at) = self.settings_at {
            builder = builder.with_position(at);
        }
        let mut closed = false;
        let mut wanted = None;
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("elitemic-settings"), builder, |ui, _| {
            egui::CentralPanel::default().frame(Frame::new().fill(p.window).inner_margin(Margin::same(MARGIN as i8))).show(ui, |ui| {
                let scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.tuning(ui, t));
                wanted = Some((scroll.content_size.y + 2.0 * MARGIN).round());
            });
            closed = ui.ctx().input(|i| i.viewport().close_requested());
        });
        if let Some(wanted) = wanted.filter(|w| self.settings_sized.is_none_or(|s| (s - w).abs() > 1.0)) {
            self.settings_sized = Some(wanted);
            #[cfg(windows)]
            {
                self.settle = 30;
            }
        }
        if closed {
            self.tuning = false;
        }
    }

    fn problem(&mut self, ui: &mut Ui, t: &Theme, title: &str, detail: &str, action: &str, retry: Request) {
        let p = t.p;
        ui.add_space(8.0);
        card(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).font(bold(13.0)).color(p.failure));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, t, action).clicked() {
                        self.busy = true;
                        self.start_error = None;
                        self.backend.send(retry);
                    }
                });
            });
            caption(ui, p.faint, detail);
        });
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.options.screenshot.clone() else { return };
        if self.shot_taken.load(Ordering::Acquire) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if !self.shot_requested && self.opened.elapsed().as_secs_f32() >= self.options.after {
            self.shot_requested = true;
            let done = self.shot_taken.clone();
            ctx.request_screenshot(move |image| {
                let mut ppm = format!("P6\n{} {}\n255\n", image.size[0], image.size[1]).into_bytes();
                ppm.extend(image.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b()]));
                let _ = fs::write(&path, ppm);
                done.store(true, Ordering::Release);
            });
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // An update renamed our exe to .old and installed the new one: hand over to it.
        #[cfg(windows)]
        if self.options.demo.is_none() && self.replaced_checked.elapsed() >= REFRESH {
            self.replaced_checked = Instant::now();
            if crate::tray::replaced() {
                crate::tray::relaunch_window();
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
        }
        self.poll();
        let t = self.theme.clone().expect("theme");
        let p = t.p;
        let caption = drawn_caption();
        let top = if caption { CAPTION + 2.0 } else { MARGIN };
        let margin = Margin { left: MARGIN as i8, right: MARGIN as i8, top: top as i8, bottom: MARGIN as i8 };
        egui::CentralPanel::default().frame(Frame::new().fill(p.window).inner_margin(margin)).show(ui, |ui| {
            if caption {
                self.caption(ui, &t);
            }
            self.header(ui, &t);
            ui.add_space(8.0);
            match self.status.clone() {
                Some(Err(error)) => {
                    self.main_card(ui, &t, None);
                    self.problem(ui, &t, text::NO_AUDIO, &error, "Повторить", Request::Refresh);
                }
                status => {
                    let status = status.and_then(Result::ok);
                    self.main_card(ui, &t, status.as_ref());
                    let retry = Request::Start { source: self.settings.source.clone(), params: self.settings.params, make_default: true };
                    if let Some(error) = self.start_error.clone() {
                        self.problem(ui, &t, text::START_FAILED, &error, "Повторить", retry);
                    } else if !text::AUTO_START && !self.busy && status.as_ref().is_some_and(|s| s.state != MicState::On) {
                        self.problem(ui, &t, text::START_FAILED, "Нужны права администратора", "Подключить", retry);
                    }
                    #[cfg(windows)]
                    if status.as_ref().is_some_and(|s| s.master_not_loaded()) {
                        ui.add_space(8.0);
                        card(ui, &t, |ui| {
                            ui.label(RichText::new("Windows не запускает фильтр").font(bold(13.0)).color(p.failure));
                            crate::widgets::caption(ui, p.faint, "EliteMic подключён к этому микрофону, но Windows его не загружает. Откройте настройки, нажмите «Собрать журналы» и отправьте файл в поддержку.");
                        });
                    }
                    if self.tuning && status.is_some() && !settings_in_window() {
                        self.tuning(ui, &t);
                    }
                }
            }
            // The panel's own min_rect spans the window, so measure where the content ended.
            let wanted = (ui.cursor().top() - ui.spacing().item_spacing.y + MARGIN).round();
            // Once per new height: until the system applies it, the old size is still reported,
            // and asking again every frame made Windows redraw the window over and over (flicker).
            let off = ctx.input(|i| i.viewport().inner_rect).is_some_and(|r| (r.height() - wanted).abs() > 1.0);
            if off && self.sized != Some(wanted) {
                #[cfg(windows)]
                {
                    self.settle = 30;
                }
                self.sized = Some(wanted);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, wanted)));
            }
            if caption {
                let edge = ctx.content_rect().shrink(0.5);
                ui.painter().with_clip_rect(ctx.content_rect()).rect_stroke(edge, CornerRadius::ZERO, Stroke::new(1.0, p.line), StrokeKind::Middle);
            }
        });
        if self.tuning && settings_in_window() {
            self.settings_window(&ctx, &t);
        }
        // The windows just changed size or theme: back above the taskbar, title bar to match.
        #[cfg(windows)]
        if self.settle > 0 {
            self.settle -= 1;
            for title in [crate::tray::WINDOW_TITLE, SETTINGS_TITLE] {
                crate::shell_win::keep_on_screen(title);
                crate::shell_win::dark_title(title, p.dark);
            }
        }
        self.screenshot(&ctx);
        ctx.request_repaint_after(Duration::from_millis(40));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn long_microphone_name_keeps_device_row_aligned_and_inside_window_margins() {
        let ctx = egui::Context::default();
        let demo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/classroom_n20.wav");
        let options = Options { demo: Some(demo), screenshot: None, after: 0.0, tuning: false, palette: Some(DARK), replace: false };
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), options);
        let theme = app.theme.clone().unwrap();
        let mut status = crate::demo::status();
        status.microphones[0].description = "Гарнитура Logitech USB Headset — Аналоговый стерео".into();
        for scale in [1.0, 1.25, 2.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(WIDTH, 300.0));
            let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(scale);
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().frame(Frame::new().inner_margin(Margin::same(MARGIN as i8))).show(ui, |ui| {
                    let right = ui.max_rect().right();
                    app.main_card(ui, &theme, Some(&status));
                    assert!(ui.min_rect().right() <= right + 0.5,
                        "card right edge {} exceeds {} at scale {}", ui.min_rect().right(), right, scale);
                });
            });
            output.textures_delta.clear();

            let rectangles = output.shapes.iter().filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            });
            let combo = rectangles.clone().find(|rect| rect.fill == theme.p.control[1]).expect("microphone selector");
            let mut buttons = rectangles.filter(|rect| rect.fill_texture_id() == theme.control.id());
            for label in ["reset", "settings"] {
                let button = buttons.next().expect(label);
                assert!((combo.rect.center().y - button.rect.center().y).abs() <= 0.5,
                    "selector center {} differs from {label} center {} at scale {scale}",
                    combo.rect.center().y, button.rect.center().y);
            }
        }
    }
}
