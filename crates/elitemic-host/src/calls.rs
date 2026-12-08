//! "A call is on" signal from EliteSIP to the filter. Softphones on the same seat record the
//! same headset, and EliteSIP runs its own echo canceller and noise suppressor: on top of
//! EliteMic's gate that cut syllables in calls. While the signal is on, the filter passes the
//! microphone through untouched.
//!
//! File `%ProgramData%\EliteMic\calls`, 16 bytes, little endian:
//! - 0..4 magic `EMCL`
//! - 4..8 layout version (1)
//! - 8..16 deadline, Unix milliseconds: the call counts as on until then.
//!
//! EliteSIP writes `now + 3000` about once a second during a call and 0 when it ends, so a
//! client that crashes mid-call releases the filter within three seconds.

use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};
use std::time::{SystemTime, UNIX_EPOCH};

use memmap2::MmapMut;

const MAGIC: u32 = u32::from_le_bytes(*b"EMCL");
const VERSION: u32 = 1;
const FILE_NAME: &str = "calls";
/// How far ahead a writer sets the deadline.
pub const HOLD_MS: u64 = 3_000;

#[repr(C)]
struct Shared {
    magic: AtomicU32,
    version: AtomicU32,
    deadline_ms: AtomicU64,
}

#[cfg(windows)]
pub fn default_path() -> PathBuf {
    crate::data_dir().join(FILE_NAME)
}

#[cfg(unix)]
pub fn default_path() -> PathBuf {
    crate::link::default_path().with_file_name(FILE_NAME)
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub struct Calls {
    map: MmapMut,
}

impl Calls {
    pub fn open() -> io::Result<Self> {
        Self::open_at(&default_path())
    }

    pub fn open_at(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        if file.metadata()?.len() < size_of::<Shared>() as u64 {
            file.set_len(size_of::<Shared>() as u64)?;
        }
        let calls = Self { map: unsafe { MmapMut::map_mut(&file)? } };
        let s = calls.shared();
        if s.magic.load(Acquire) != MAGIC || s.version.load(Relaxed) != VERSION {
            s.version.store(VERSION, Relaxed);
            s.deadline_ms.store(0, Relaxed);
            s.magic.store(MAGIC, Release);
        }
        Ok(calls)
    }

    fn shared(&self) -> &Shared {
        assert!(self.map.len() >= size_of::<Shared>());
        // SAFETY: page aligned, large enough, atomics only (valid for every bit pattern).
        unsafe { &*(self.map.as_ptr() as *const Shared) }
    }

    /// Whether a call is on at `now_ms`. No allocation, no system call: safe in `APOProcess`.
    pub fn active_at(&self, now_ms: u64) -> bool {
        now_ms < self.shared().deadline_ms.load(Relaxed)
    }

    pub fn active(&self) -> bool {
        self.active_at(now_ms())
    }

    /// Writer side (EliteSIP, `elitemic call on`): the call is on until `deadline_ms`.
    pub fn hold_until(&self, deadline_ms: u64) {
        self.shared().deadline_ms.store(deadline_ms, Relaxed);
    }

    pub fn end(&self) {
        self.hold_until(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_round_trip_and_layout() {
        let dir = std::env::temp_dir().join(format!("elitemic-calls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("calls");
        let writer = Calls::open_at(&path).unwrap();
        let reader = Calls::open_at(&path).unwrap();
        assert!(!reader.active_at(1_000));
        writer.hold_until(5_000);
        assert!(reader.active_at(4_999));
        assert!(!reader.active_at(5_000));
        writer.end();
        assert!(!reader.active_at(1));
        writer.hold_until(0x0102_0304_0506_0708);
        drop((writer, reader));
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"EMCL");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 1);
        assert_eq!(u64::from_le_bytes(bytes[8..16].try_into().unwrap()), 0x0102_0304_0506_0708);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
