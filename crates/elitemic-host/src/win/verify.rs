//! Did Windows really load the filter? The registry only says where it was written: whether
//! the audio engine honours a slot depends on the Windows build and the driver (Windows 11
//! 24H2 stopped loading stream effects on some microphones and kept the legacy slot; other
//! drivers do the opposite). So after the audio restart every filtered microphone is recorded
//! for a moment; one that did not get the filter is moved to the other slot once, and the
//! verdict is kept under `HKLM\SOFTWARE\EliteMic\Endpoints\{guid}` so the five-minute task
//! does not restart Windows audio again and again. A new EliteMic version checks anew.

use std::thread;
use std::time::Duration;

use anyhow::Result;

use super::devices::{self, Endpoint, Probe};
use super::reg::{self, Access, Key, Value};
use super::{endpoint_guid, fx_path, install, restore, values, AllReport, PENDING_RESTART, STATE};
use crate::apo_plan::{self, Mode};

const ENDPOINTS: &str = r"SOFTWARE\EliteMic\Endpoints";
const LOADED: &str = "Loaded";
const VERSION: &str = "Version";
const SLOT: &str = "Slot";

#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub loaded: bool,
    pub version: String,
    pub slot: String,
}

impl Verdict {
    /// Made by this version; an update may load where the old one did not.
    pub fn is_current(&self) -> bool {
        self.version == env!("CARGO_PKG_VERSION")
    }
}

fn path(guid: &str) -> String {
    format!(r"{ENDPOINTS}\{guid}")
}

pub fn verdict(guid: &str) -> Option<Verdict> {
    let key = Key::open(&path(guid), Access::Read).ok().flatten()?;
    Some(Verdict { loaded: key.get(LOADED).ok().flatten()?.as_dword()? != 0, version: key.get_string(VERSION)?, slot: key.get_string(SLOT)? })
}

fn save(guid: &str, slot: &str, loaded: bool) -> Result<()> {
    let key = Key::create(&path(guid), false)?;
    key.set(LOADED, &Value::dword(loaded as u32))?;
    key.set(VERSION, &Value::string(env!("CARGO_PKG_VERSION")))?;
    key.set(SLOT, &Value::string(slot))?;
    Ok(())
}

pub fn forget_all() -> Result<()> {
    Ok(reg::delete_tree(ENDPOINTS)?)
}

/// Endpoints (`{guid}`) on which this version found that Windows does not load the filter.
pub fn not_loaded() -> Vec<String> {
    let Ok(Some(key)) = Key::open(ENDPOINTS, Access::Read) else { return Vec::new() };
    key.subkeys().into_iter().filter(|guid| verdict(guid).is_some_and(|v| v.is_current() && !v.loaded)).collect()
}

fn slot_of(guid: &str) -> Option<&'static str> {
    let fx = Key::open(&fx_path(guid), Access::Read).ok().flatten()?;
    apo_plan::installed_slot(|name| values(&fx, name))
}

/// Checks every filtered microphone that has no verdict from this version, moving the filter
/// to the other slot where Windows did not load it. Restarts Windows audio for each move, at
/// most three times, and never while somebody records (the next run continues).
pub(super) fn verify(mics: &[Endpoint], first: Mode, report: &mut AllReport) -> Result<()> {
    let mut moved: Vec<&str> = Vec::new();
    for _ in 0..3 {
        let mut changed = false;
        for mic in mics {
            let guid = endpoint_guid(&mic.id);
            let Some(slot) = slot_of(guid) else { continue };
            if verdict(guid).is_some_and(|v| v.is_current() && v.slot == slot) {
                continue;
            }
            match devices::probe(&mic.id) {
                Probe::Loaded => save(guid, slot, true)?,
                Probe::Unknown(why) => {
                    let note = format!("{}: not checked ({why})", mic.name);
                    if !report.notes.contains(&note) {
                        report.notes.push(note);
                    }
                }
                Probe::NotLoaded => {
                    if let Some(other) = apo_plan::alternative(first, slot).filter(|_| !moved.contains(&guid)) {
                        moved.push(guid);
                        restore(guid)?;
                        if install(guid, other).is_ok() {
                            report.notes.push(format!("{}: Windows did not load the filter from slot {slot}, trying {other:?}", mic.name));
                            changed = true;
                            continue;
                        }
                        install(guid, first)?;
                    } else if apo_plan::is_fallback(first, slot) {
                        // Neither slot works: back to the first one, where the next version looks again.
                        restore(guid)?;
                        install(guid, first)?;
                        changed = true;
                    }
                    save(guid, slot_of(guid).unwrap_or(slot), false)?;
                    report.failed.push(mic.name.clone());
                }
            }
        }
        if !changed {
            break;
        }
        let state = Key::create(STATE, false)?;
        if !devices::recording_processes().is_empty() {
            state.set(PENDING_RESTART, &Value::dword(1))?;
            report.pending = true;
            break;
        }
        super::restart_audio()?;
        state.delete(PENDING_RESTART)?;
        report.restarted = true;
        // The endpoints come back a moment after the services report running.
        thread::sleep(Duration::from_secs(2));
    }
    Ok(())
}
