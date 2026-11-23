//! `elitemic-gui --tray`: started at login. Creates the virtual microphone, then sits in the
//! tray (no window, no GL). Left click opens the window, right click EliteMic's own menu
//! (`elitemic-gui --menu X Y`, drawn like the window). Closing the window leaves this
//! running, so the filter keeps working.

use std::env;
use std::process::{self, Command, Stdio};
use std::thread;
use std::time::Duration;

use elitemic_host::link::Link;
use elitemic_host::mic::{self, MicState, OnOptions};
use elitemic_host::settings::Settings;

use crate::brand;
use crate::instance::{self, Role};
use crate::sni::{Handlers, TrayIcon};

/// Icon size in pixels; panels scale it down (EliteSIP uses the same).
const ICON: usize = 64;
/// Same state colours as the EliteSIP tray: working green, off red.
const ON: [u8; 3] = [0x00, 0xff, 0x00];
const OFF: [u8; 3] = [0xff, 0x00, 0x00];

fn spawn_self(args: &[&str]) {
    let Ok(exe) = env::current_exe() else { return };
    if let Ok(mut child) = Command::new(exe).args(args).stdin(Stdio::null()).spawn() {
        thread::spawn(move || child.wait());
    }
}

pub fn open_window() {
    spawn_self(&[]);
}

/// A second right click on the icon closes the open menu instead of opening another one.
fn open_menu(x: i32, y: i32) {
    if !instance::send(Role::Menu, "close") {
        spawn_self(&["--menu", &x.to_string(), &y.to_string()]);
    }
}

pub fn quit_everything() {
    instance::send(Role::Window, "quit");
    instance::send(Role::Menu, "close");
    instance::send(Role::Tray, "quit");
}

pub fn set_bypass(bypass: bool) {
    if let Ok(link) = Link::open() {
        link.set_bypass(bypass);
    }
    let mut settings = Settings::load();
    settings.bypass = bypass;
    let _ = settings.save();
}

pub fn status_text(bypass: bool) -> &'static str {
    if bypass {
        "Выключено: голоса вокруг не убираются"
    } else {
        "Работает: убирает голоса вокруг"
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
            // Like EliteSIP and EliteRec: a minute after login ask the updater to look at the channel.
            thread::sleep(Duration::from_secs(60));
            let _ = elitemic_host::update::request_check();
        })
    };
    let icons = [brand::mark_rgba(ICON, ON), brand::mark_rgba(ICON, OFF)];
    let mut icon = match TrayIcon::start(Handlers { activate: Box::new(open_window), menu: Box::new(open_menu) }) {
        Ok(icon) => icon,
        Err(error) => {
            eprintln!("elitemic: no tray: {error}");
            let _ = starter.join();
            return;
        }
    };
    let mut link = None;
    let mut shown = None;
    loop {
        if link.is_none() {
            link = Link::open().ok();
            if let Some(link) = &link {
                link.set_bypass(settings.bypass);
            }
        }
        // The window and the menu flip the same switch through the link.
        let bypass = link.as_ref().map_or(settings.bypass, Link::bypass);
        if shown != Some(bypass) {
            shown = Some(bypass);
            icon.update(&format!("EliteMic — {}", status_text(bypass).to_lowercase()), ICON, &icons[bypass as usize]);
        }
        thread::sleep(Duration::from_millis(500));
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
