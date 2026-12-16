//! One text file with everything needed to see why a machine does not filter or draws the
//! window wrong: Windows build, every microphone's effect registration, what Windows loaded,
//! the filter's log. Made by "Собрать журналы" in the settings window and `elitemic diagnose`;
//! needs no administrator rights.

use std::fmt::Write as _;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use super::devices;
use super::reg::{Access, Key};
use super::{blocker, effect_info, endpoint_guid, fx_path, status, system, verify, BACKUP, CAPTURE, CREATE_NO_WINDOW, STATE};
use crate::apo_plan;
use crate::link::Link;

const LOG_LINES: usize = 400;

fn tail(path: &Path, lines: usize) -> String {
    match fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let all: Vec<&str> = text.lines().collect();
            all[all.len().saturating_sub(lines)..].join("\n")
        }
        Err(error) => format!("({}: {error})", path.display()),
    }
}

fn section(out: &mut String, title: &str) {
    let _ = write!(out, "\n== {title} ==\n");
}

/// Names of the effect slots, so the report reads without the Windows headers at hand.
fn label(name: &str) -> &'static str {
    use apo_plan::*;
    let known = [
        (LFX, "LFX"),
        (GFX, "GFX"),
        (SFX, "SFX"),
        (MFX, "MFX"),
        (EFX, "EFX"),
        (SFX_COMPOSITE, "SFX list"),
        (MFX_COMPOSITE, "MFX list"),
        (EFX_COMPOSITE, "EFX list"),
        (SFX_MODES, "SFX modes"),
        (EFX_MODES, "EFX modes"),
        (DISABLE_ENHANCEMENTS, "enhancements off"),
        ("{d3993a3f-99c2-4402-b5ec-a92a0367664b},6", "MFX modes"),
        ("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},0", "association"),
        ("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},3", "UI"),
    ];
    known.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map_or("", |(_, label)| label)
}

/// `{clsid}` strings inside a value, with what is registered for each.
fn effects(text: &str) -> String {
    let mut out = String::new();
    for part in text.split(['[', ']', ',', ' ']).filter(|p| p.len() == 38 && p.starts_with('{') && p.ends_with('}')) {
        let (dll, name) = effect_info(part);
        if dll.is_none() && name.is_none() {
            continue;
        }
        let company = dll.as_deref().and_then(system::file_company);
        let _ = write!(
            out,
            "\n        {part} = {} | {} | {}",
            name.as_deref().unwrap_or("?"),
            dll.as_deref().unwrap_or("no dll"),
            company.as_deref().unwrap_or("no company")
        );
    }
    out
}

fn dump_key(out: &mut String, path: &str, indent: &str) {
    match Key::open(path, Access::Read) {
        Ok(Some(key)) => {
            let values = key.values();
            if values.is_empty() {
                let _ = writeln!(out, "{indent}(empty)");
            }
            for (name, value) in values {
                let text = value.describe();
                let _ = writeln!(out, "{indent}{name} {} = {text}{}", label(&name), effects(&text));
            }
        }
        Ok(None) => {
            let _ = writeln!(out, "{indent}(no key)");
        }
        Err(error) => {
            let _ = writeln!(out, "{indent}(cannot read: {error})");
        }
    }
}

fn windows_version(out: &mut String) {
    let Ok(Some(key)) = Key::open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", Access::Read) else { return };
    let text = |name: &str| key.get_string(name).unwrap_or_default();
    let update = key.get("UBR").ok().flatten().and_then(|v| v.as_dword()).unwrap_or(0);
    let _ = writeln!(out, "windows: {} {} build {}.{update}", text("ProductName"), text("DisplayVersion"), text("CurrentBuildNumber"));
}

/// Scheduled tasks, audio services, video driver and the microphone privacy switches, through
/// one PowerShell run (UTF-8, so the Russian Windows output survives).
fn system_facts() -> String {
    const SCRIPT: &str = r#"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$ErrorActionPreference = 'SilentlyContinue'
'-- tasks'
Get-ScheduledTask -TaskPath '\EliteMic\' | ForEach-Object { $i = $_ | Get-ScheduledTaskInfo; '{0}: state {1}, last run {2}, result {3}, next {4}' -f $_.TaskName, $_.State, $i.LastRunTime, $i.LastTaskResult, $i.NextRunTime }
'-- services'
Get-Service Audiosrv, AudioEndpointBuilder | ForEach-Object { '{0}: {1}' -f $_.Name, $_.Status }
'-- video'
Get-CimInstance Win32_VideoController | ForEach-Object { '{0} | driver {1} | {2}' -f $_.Name, $_.DriverVersion, $_.VideoModeDescription }
'-- microphone privacy'
$c = 'Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone'
'machine: ' + (Get-ItemProperty "HKLM:\$c").Value
'user: ' + (Get-ItemProperty "HKCU:\$c").Value
'user, desktop apps: ' + (Get-ItemProperty "HKCU:\$c\NonPackaged").Value
'-- sessions'
'session {0} ({1}), user {2}' -f [Diagnostics.Process]::GetCurrentProcess().SessionId, $env:SESSIONNAME, [Environment]::UserName
"#;
    let run = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT]).creation_flags(CREATE_NO_WINDOW).output();
    match run {
        Ok(out) => format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        Err(error) => format!("(powershell: {error})"),
    }
}

fn microphones(out: &mut String) {
    let default = devices::default_microphone();
    let active = devices::microphones().unwrap_or_default();
    let mut guids: Vec<String> = active.iter().map(|m| endpoint_guid(&m.id).to_string()).collect();
    // Unplugged headsets that still carry the filter or its backup.
    for guid in super::endpoints_with_traces() {
        if !guids.iter().any(|g| g.eq_ignore_ascii_case(&guid)) {
            guids.push(guid);
        }
    }
    for guid in guids {
        let mic = active.iter().find(|m| endpoint_guid(&m.id).eq_ignore_ascii_case(&guid));
        let name = mic.map_or("(not connected)", |m| m.name.as_str());
        let is_default = mic.is_some_and(|m| default.as_deref() == Some(m.id.as_str()));
        let _ = write!(out, "\n{name} {guid}{}\n", if is_default { " [default]" } else { "" });
        if let Some(mic) = mic {
            if let Some(reason) = blocker(&mic.id) {
                let _ = writeln!(out, "    cannot be filtered: {reason}");
            }
        }
        match verify::verdict(&guid) {
            Some(v) => {
                let _ = writeln!(out, "    test recording: filter {} in slot {} (EliteMic {})", if v.loaded { "loaded" } else { "NOT loaded" }, v.slot, v.version);
            }
            None => {
                let _ = writeln!(out, "    test recording: not made yet");
            }
        }
        let _ = writeln!(out, "    FxProperties:");
        dump_key(out, &fx_path(&guid), "      ");
        let _ = writeln!(out, "    endpoint:");
        match Key::open(&format!(r"{CAPTURE}\{guid}"), Access::Read) {
            Ok(Some(key)) => {
                let _ = writeln!(out, "      DeviceState = {}", key.get("DeviceState").ok().flatten().map_or("?".into(), |v| v.describe()));
            }
            _ => {
                let _ = writeln!(out, "      (no key)");
            }
        }
        let backup = format!(r"{BACKUP}\{guid}");
        if Key::open(&backup, Access::Read).ok().flatten().is_some() {
            let _ = writeln!(out, "    before EliteMic:");
            dump_key(out, &backup, "      ");
        }
    }
}

/// The whole report. `extra`: what only the caller knows (the window: renderer, scale).
pub fn report(extra: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "EliteMic {} diagnostic report", env!("CARGO_PKG_VERSION"));
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let _ = writeln!(out, "made: {:04}-{:02}-{:02} {:02}:{:02} local time", now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute);
    windows_version(&mut out);
    let _ = writeln!(out, "program: {}", std::env::current_exe().map_or("?".into(), |p| p.display().to_string()));
    let _ = writeln!(out, "administrator: {}", system::is_elevated());
    if !extra.trim().is_empty() {
        section(&mut out, "window");
        let _ = writeln!(out, "{}", extra.trim());
    }

    section(&mut out, "filter");
    match status() {
        Ok(s) => {
            let _ = writeln!(out, "state: {:?}", s.state);
            let _ = writeln!(out, "dll: {}", s.dll.as_ref().map_or("not registered".into(), |d| format!("{}{}", d.display(), if d.is_file() { "" } else { " (missing!)" })));
            let _ = writeln!(out, "default microphone: {}", s.default_source.as_deref().unwrap_or("none"));
            let _ = writeln!(out, "recorded through the filter: {}", s.master.as_deref().unwrap_or("none"));
            let _ = writeln!(out, "not loaded by Windows: {:?}", s.not_loaded);
        }
        Err(error) => {
            let _ = writeln!(out, "status failed: {error:#}");
        }
    }
    let _ = writeln!(out, "recording now: {:?}", devices::recording_processes());
    let _ = writeln!(out, "EliteSIP call signal: {}", crate::calls::Calls::open().is_ok_and(|c| c.active()));
    match Link::open() {
        Ok(link) => {
            let _ = writeln!(out, "link: {:?}", link.snapshot());
            let _ = writeln!(out, "link params: {:?}, switched off: {}", link.params(), link.bypass());
        }
        Err(error) => {
            let _ = writeln!(out, "link: {error}");
        }
    }
    if let Ok(Some(state)) = Key::open(STATE, Access::Read) {
        let _ = writeln!(out, "audio restart pending: {}", state.get(super::PENDING_RESTART).ok().flatten().is_some());
    }

    section(&mut out, "microphones");
    microphones(&mut out);

    section(&mut out, "system");
    let _ = writeln!(out, "{}", system_facts().trim());

    section(&mut out, "settings");
    let _ = writeln!(out, "{}", tail(&crate::settings::path(), 50));
    if let Some((line, _)) = crate::update::status() {
        let _ = writeln!(out, "update: {line}");
    }

    let data = crate::data_dir();
    section(&mut out, "apo.log (what Windows asked of the filter)");
    let _ = writeln!(out, "{}", tail(&data.join("apo.log"), LOG_LINES));
    section(&mut out, "gui.log");
    let _ = writeln!(out, "{}", tail(&gui_log(), 100));
    out
}

/// Where the window writes what went wrong with it (it has no console).
pub fn gui_log() -> PathBuf {
    crate::settings::path().with_file_name("gui.log")
}

fn desktop() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) }.ok()?;
    let text = unsafe { path.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(path.0 as *const _)) };
    text.map(PathBuf::from).filter(|p| p.is_dir())
}

/// Writes the report to the desktop (the temp folder if there is none) and returns the file.
pub fn save_report(extra: &str) -> Result<PathBuf> {
    let text = report(extra);
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let name = format!("EliteMic-журнал-{:04}{:02}{:02}-{:02}{:02}.txt", now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute);
    let path = desktop().unwrap_or_else(std::env::temp_dir).join(name);
    // With a byte order mark, so Notepad on any Windows reads the Russian text.
    fs::write(&path, [&[0xef, 0xbb, 0xbf][..], text.as_bytes()].concat()).with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

/// Shows the saved report in Explorer, selected, ready to be sent.
pub fn reveal(path: &Path) {
    let _ = Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
}
