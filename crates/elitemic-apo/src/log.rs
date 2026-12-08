//! `%ProgramData%\EliteMic\apo.log`: what the audio engine asked for, for diagnosing a
//! headset that does not get filtered. Never written from the real-time path except once
//! on a panic.

use std::fmt::Display;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

const LIMIT: u64 = 512 * 1024;

pub fn log(message: impl Display) {
    let path = elitemic_host::data_dir().join("apo.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = fs::rename(&path, path.with_extension("old.log"));
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let line = format!("{secs} pid {} {message}", std::process::id());
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut file) => {
            let _ = writeln!(file, "{line}");
        }
        // The service's own temp folder, when the shared folder is not writable from audiodg.
        Err(error) => {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("elitemic-apo.log")) {
                let _ = writeln!(file, "{line} (shared log {}: {error})", path.display());
            }
        }
    }
}
