//! `elitemic-gui --tray`: started at login. Creates the virtual microphone, then sits in the
//! tray (StatusNotifierItem, no window, no GL) with "open the window", the filter switch and
//! "quit". Closing the window leaves this running, so the filter keeps working.

use std::env;
use std::process::{self, Command, Stdio};
use std::thread;
use std::time::Duration;

use elitemic_host::link::Link;
use elitemic_host::mic::{self, MicState, OnOptions};
use elitemic_host::settings::Settings;
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{Icon, MenuItem, ToolTip};

use crate::brand;
use crate::instance::{self, Role};

struct Tray {
    bypass: bool,
    icons: [Vec<Icon>; 2],
}

fn icons(dim: bool) -> Vec<Icon> {
    [22, 32, 48]
        .into_iter()
        .map(|size| {
            let data = brand::icon_rgba(size)
                .chunks_exact(4)
                .flat_map(|c| [if dim { c[3] / 2 } else { c[3] }, c[0], c[1], c[2]])
                .collect();
            Icon { width: size as i32, height: size as i32, data }
        })
        .collect()
}

fn open_window() {
    let Ok(exe) = env::current_exe() else { return };
    if let Ok(mut child) = Command::new(exe).stdin(Stdio::null()).spawn() {
        thread::spawn(move || child.wait());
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

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "elitemic".into()
    }

    fn title(&self) -> String {
        "EliteMic".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icons[self.bypass as usize].clone()
    }

    fn tool_tip(&self) -> ToolTip {
        let state = if self.bypass { "голоса вокруг не убираются" } else { "убирает голоса вокруг" };
        ToolTip { title: "EliteMic".into(), description: state.into(), ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        open_window();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem { label: "Открыть окно".into(), activate: Box::new(|_: &mut Self| open_window()), ..Default::default() }.into(),
            CheckmarkItem {
                label: "Убирать голоса вокруг".into(),
                checked: !self.bypass,
                activate: Box::new(|this: &mut Self| {
                    this.bypass = !this.bypass;
                    set_bypass(this.bypass);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Выход".into(),
                activate: Box::new(|_: &mut Self| {
                    instance::send(Role::Window, "quit");
                    process::exit(0);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// What the old login entry (`elitemic on --default --wait 30`) did.
fn start_mic(settings: &Settings) {
    if let Err(error) = mic::wait_for_server(Duration::from_secs(60)) {
        eprintln!("elitemic: {error:#}");
        return;
    }
    let on = mic::status().is_ok_and(|s| s.state == MicState::On);
    if !on {
        if let Err(error) = mic::on(&OnOptions { source: settings.source.as_deref(), plugin: None, params: settings.params }) {
            eprintln!("elitemic: {error:#}");
            return;
        }
    }
    if let Err(error) = mic::set_default() {
        eprintln!("elitemic: {error:#}");
    }
}

/// `skip_mic`: started by the window, which creates the microphone itself.
pub fn run(skip_mic: bool) {
    if instance::claim(Role::Tray, |message| {
        if message == "quit" {
            process::exit(0);
        }
    })
    .is_none()
    {
        return;
    }
    let settings = Settings::load();
    let starter = {
        let settings = settings.clone();
        thread::spawn(move || {
            if !skip_mic {
                start_mic(&settings);
            }
        })
    };
    let tray = Tray { bypass: settings.bypass, icons: [icons(false), icons(true)] };
    // At login the panel may come up after us; the tray then appears once it does.
    let handle = match tray.assume_sni_available(true).spawn() {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("elitemic: no tray: {error}");
            let _ = starter.join();
            return;
        }
    };
    let _ = starter.join();
    let mut link = None;
    loop {
        if link.is_none() {
            link = Link::open().ok();
            if let Some(link) = &link {
                link.set_bypass(settings.bypass);
            }
        }
        // The window flips the same switch through the link.
        if let Some(bypass) = link.as_ref().map(Link::bypass) {
            if handle.update(|t: &mut Tray| t.bypass).is_some_and(|b| b != bypass) {
                handle.update(|t: &mut Tray| t.bypass = bypass);
            }
        }
        if handle.is_closed() {
            return;
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Started by the window when no tray runs, so closing the window keeps EliteMic in the tray.
pub fn spawn() {
    if instance::running(Role::Tray) {
        return;
    }
    if let Ok(exe) = env::current_exe() {
        let _ = Command::new(exe).args([elitemic_host::autostart::TRAY_ARG, "--no-mic"]).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
    }
}
