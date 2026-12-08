pub mod apo_plan;
pub mod update;
pub mod autostart;
pub mod calls;
pub mod link;
#[cfg(unix)]
pub mod pactl;
pub mod settings;
#[cfg(unix)]
pub mod virtual_mic;
#[cfg(windows)]
pub mod win;

/// The platform's microphone integration: a virtual source on Linux, an APO on Windows.
pub mod mic {
    #[cfg(unix)]
    pub use crate::virtual_mic::*;
    #[cfg(windows)]
    pub use crate::win::*;
}

/// `%ProgramData%\EliteMic`, shared by the filter (inside audiodg.exe) and the window.
#[cfg(windows)]
pub fn data_dir() -> std::path::PathBuf {
    std::env::var_os("ProgramData").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\ProgramData".into()).join("EliteMic")
}

use elitemic_dsp::Params;

pub const PARAM_COUNT: usize = 6;

pub fn params_to_array(p: &Params) -> [f32; PARAM_COUNT] {
    [p.vad_threshold, p.floor_db, p.margin_db, p.hold_ms, p.attenuation_db, p.recovery_db_per_s]
}

pub fn params_from_array(a: [f32; PARAM_COUNT]) -> Params {
    Params {
        vad_threshold: a[0],
        floor_db: a[1],
        margin_db: a[2],
        hold_ms: a[3],
        attenuation_db: a[4],
        recovery_db_per_s: a[5],
    }
}

/// LADSPA control values in port order; the VAD threshold is a percentage there.
pub fn ladspa_controls(p: &Params) -> [f32; PARAM_COUNT] {
    let mut a = params_to_array(p);
    a[0] *= 100.0;
    a
}

pub fn params_from_ladspa(mut a: [f32; PARAM_COUNT]) -> Params {
    a[0] /= 100.0;
    params_from_array(a)
}
