#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod backend;
mod brand;
mod demo;
mod fonts;
#[cfg(target_os = "linux")]
mod instance;
mod menu;
mod meter;
#[cfg(target_os = "linux")]
mod sni;
mod theme;
#[cfg(target_os = "linux")]
mod tray;
#[cfg(windows)]
#[path = "tray_win.rs"]
mod tray;
mod widgets;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{IconData, ViewportBuilder};

fn options() -> app::Options {
    let mut options = app::Options { demo: None, screenshot: None, after: 3.0, tuning: false, palette: None, replace: false };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => options.demo = args.next().map(PathBuf::from),
            "--screenshot" => options.screenshot = args.next().map(PathBuf::from),
            "--after" => options.after = args.next().and_then(|v| v.parse().ok()).unwrap_or(3.0),
            "--tuning" => options.tuning = true,
            "--replace" => options.replace = true,
            #[cfg(target_os = "linux")]
            elitemic_host::autostart::TRAY_ARG => {
                tray::run(args.any(|a| a == "--no-mic"));
                std::process::exit(0);
            }
            #[cfg(windows)]
            elitemic_host::autostart::TRAY_ARG => {
                tray::run();
                std::process::exit(0);
            }
            "--light" => options.palette = Some(theme::LIGHT),
            "--dark" => options.palette = Some(theme::DARK),
            "--icon" => {
                // Packaging helper: --icon out.svg, or --icon out.pam 128 (RGBA PAM, convert with ffmpeg).
                let path = args.next().map(PathBuf::from).expect("--icon PATH [SIZE]");
                if path.extension().is_some_and(|e| e == "svg") {
                    std::fs::write(path, brand::icon_svg()).expect("write icon");
                    std::process::exit(0);
                }
                let size = args.next().and_then(|v| v.parse().ok()).unwrap_or(128);
                let mut pam = format!("P7\nWIDTH {size}\nHEIGHT {size}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n").into_bytes();
                pam.extend(brand::icon_rgba(size));
                std::fs::write(path, pam).expect("write icon");
                std::process::exit(0);
            }
            "--version" => {
                println!("elitemic-gui {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument {other}\nusage: elitemic-gui [--light|--dark]");
                std::process::exit(2);
            }
        }
    }
    options
}

fn main() -> eframe::Result {
    #[cfg(windows)]
    tray::remember_exe();
    if std::env::args().nth(1).as_deref() == Some("--menu") {
        let at: Vec<f32> = std::env::args().skip(2).filter_map(|v| v.parse().ok()).collect();
        let anchor = eframe::egui::pos2(at.first().copied().unwrap_or(0.0), at.get(1).copied().unwrap_or(0.0));
        let native = eframe::NativeOptions { viewport: menu::viewport(anchor.x, anchor.y), ..Default::default() };
        return eframe::run_native("EliteMic menu", native, Box::new(move |cc| Ok(Box::new(menu::Menu::new(cc, anchor)))));
    }
    let options = options();
    // Opening the app again (menu, tray) brings the open window forward.
    #[cfg(target_os = "linux")]
    if options.demo.is_none() && options.screenshot.is_none() && instance::send(instance::Role::Window, "show") {
        return Ok(());
    }
    #[cfg(windows)]
    if options.demo.is_none() && options.screenshot.is_none() && tray::show_existing_window(options.replace) {
        return Ok(());
    }
    let icon = IconData { rgba: brand::icon_rgba(64), width: 64, height: 64 };
    let native = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("EliteMic")
            .with_app_id("elitemic")
            .with_inner_size([app::WIDTH, 260.0])
            .with_resizable(false)
            .with_decorations(!app::drawn_caption())
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };
    eframe::run_native("EliteMic", native, Box::new(move |cc| Ok(Box::new(app::App::new(cc, options)))))
}
