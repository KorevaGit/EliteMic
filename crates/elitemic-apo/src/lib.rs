//! `elitemic_apo.dll`: the EliteMic filter as a Windows audio processing object. Windows loads
//! it into audiodg.exe for the capture endpoint it is registered on (see
//! `elitemic_host::win`), so every application recording that microphone gets filtered sound.

#[cfg(windows)]
mod aggregate;
#[cfg(windows)]
mod apo;
#[cfg(windows)]
mod log;

#[cfg(windows)]
pub use apo::{DllCanUnloadNow, DllGetClassObject};
