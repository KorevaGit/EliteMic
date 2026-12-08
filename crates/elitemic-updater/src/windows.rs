//! The real Windows machine: the uninstall entry for the version, the NSIS installer run
//! silently (`/S`) from the SYSTEM task `EliteMic\Update`.
//!
//! The installer renames the running files (window, tray, this updater, the filter DLL inside
//! audiodg) and puts the new ones next to them, so nothing is closed; the new filter is loaded
//! by the Windows audio restart, which `elitemic on --all --reload` does only when nobody
//! records. Still, nothing is installed during a call: the tick waits for the next one.

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use elitemic_host::update::parse_version;

use crate::run::{Machine, RunningApp};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const UNINSTALL: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\EliteMic";

fn run(program: &str, args: &[&str]) -> (i32, String) {
    match Command::new(program).args(args).creation_flags(CREATE_NO_WINDOW).output() {
        Ok(out) => (out.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))),
        Err(error) => (127, error.to_string()),
    }
}

pub struct System;

impl Machine for System {
    fn installed_version(&self) -> Option<[u32; 3]> {
        let (code, out) = run("reg", &["query", UNINSTALL, "/v", "DisplayVersion", "/reg:64"]);
        (code == 0).then(|| out.lines().find(|l| l.contains("DisplayVersion")).and_then(|l| l.split_whitespace().last()).and_then(parse_version)).flatten()
    }

    /// Nothing to close: the running window and tray keep their renamed exe until next login.
    fn running_apps(&self) -> Vec<RunningApp> {
        Vec::new()
    }

    fn stop(&self, _apps: &[RunningApp]) {}

    fn install(&self, package: &Path) -> (bool, String) {
        let busy = elitemic_host::win::recording_processes();
        if !busy.is_empty() {
            return (false, format!("микрофон занят ({}) — поставлю в следующий раз, чтобы не оборвать звонок", busy.join(", ")));
        }
        let package = package.to_string_lossy();
        let (code, out) = run(&package, &["/S"]);
        (code == 0, if out.trim().is_empty() { format!("установщик завершился с кодом {code}") } else { out })
    }

    fn relaunch(&self, _apps: &[RunningApp]) {}
}
