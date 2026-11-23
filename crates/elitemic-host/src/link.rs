//! Shared memory between the LADSPA plugin (running inside the sound server) and the
//! window or CLI. The plugin publishes levels and a short history; the other side sends
//! parameters, the bypass switch and "forget the speaker" requests. Every field is an
//! atomic, so a torn or stale file can never crash either side.

#[cfg(unix)]
use std::env;
use std::fs::OpenOptions;
use std::io;
use std::mem::size_of;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use elitemic_dsp::{FrameInfo, Params};
use memmap2::MmapMut;

use crate::{params_from_array, params_to_array, PARAM_COUNT};

const MAGIC: u32 = u32::from_le_bytes(*b"EMLK");
const VERSION: u32 = 4;
pub const HISTORY: usize = 1024;
const FILE_NAME: &str = "elitemic.link";

#[repr(C)]
struct Shared {
    magic: AtomicU32,
    version: AtomicU32,
    frames: AtomicU64,
    speaker_time: AtomicU64,
    input_db: AtomicU32,
    level_db: AtomicU32,
    output_db: AtomicU32,
    vad: AtomicU32,
    speaker_db: AtomicU32,
    threshold_db: AtomicU32,
    open: AtomicU32,
    bypassed: AtomicU32,
    control_seq: AtomicU32,
    bypass: AtomicU32,
    reset_seq: AtomicU32,
    instances: AtomicU32,
    activations: AtomicU32,
    /// Instance that publishes levels; Windows runs one filter per capture stream, and only
    /// one of them may drive the meter and the remembered voice.
    publisher: AtomicU32,
    publisher_ms: AtomicU64,
    instance_seq: AtomicU32,
    params: [AtomicU32; PARAM_COUNT],
    history: [AtomicU32; HISTORY],
}

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Relaxed))
}

fn store(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Relaxed);
}

/// One history entry: denoised level in 0.01 dB steps above -200 dB, plus the gate state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub level_db: f32,
    pub open: bool,
}

impl Sample {
    fn pack(self) -> u32 {
        let centi = ((self.level_db.max(-200.0) + 200.0) * 100.0).round().clamp(0.0, u16::MAX as f32) as u32;
        centi | (self.open as u32) << 16
    }

    fn unpack(v: u32) -> Self {
        Self { level_db: (v & 0xffff) as f32 / 100.0 - 200.0, open: v & 1 << 16 != 0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snapshot {
    pub frames: u64,
    pub input_db: f32,
    pub level_db: f32,
    pub output_db: f32,
    pub vad: f32,
    pub speaker_db: Option<f32>,
    pub threshold_db: f32,
    pub open: bool,
    pub bypassed: bool,
    /// Live plugin instances and how often the sound server (re)activated one; diagnostics.
    pub instances: u32,
    pub activations: u32,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A publisher silent for this long is gone (its stream stopped without dropping the feed).
const PUBLISHER_TIMEOUT_MS: u64 = 300;

/// `%ProgramData%\EliteMic\elitemic.link`: the filter runs inside audiodg.exe (LOCAL SERVICE)
/// and the window in the user session, so the file lives in a machine-wide folder that the
/// installer opens to both.
#[cfg(windows)]
pub fn default_path() -> PathBuf {
    crate::data_dir().join(FILE_NAME)
}

#[cfg(unix)]
pub fn default_path() -> PathBuf {
    let uid = unsafe { libc::getuid() };
    let run = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
    if run.is_dir() {
        run.join(FILE_NAME)
    } else {
        env::temp_dir().join(format!("elitemic-{uid}.link"))
    }
}

pub struct Link {
    map: MmapMut,
}

impl Link {
    pub fn open() -> io::Result<Self> {
        Self::open_at(&default_path())
    }

    pub fn open_at(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(path)?;
        if file.metadata()?.len() < size_of::<Shared>() as u64 {
            file.set_len(size_of::<Shared>() as u64)?;
        }
        let map = unsafe { MmapMut::map_mut(&file)? };
        let link = Self { map };
        let s = link.shared();
        if s.magic.load(Acquire) != MAGIC || s.version.load(Relaxed) != VERSION {
            s.version.store(VERSION, Relaxed);
            for (slot, value) in s.params.iter().zip(params_to_array(&Params::default())) {
                store(slot, value);
            }
            s.magic.store(MAGIC, Release);
        }
        Ok(link)
    }

    fn shared(&self) -> &Shared {
        assert!(self.map.len() >= size_of::<Shared>());
        // SAFETY: the mapping is page aligned, large enough, and Shared holds only atomics,
        // which are valid for every bit pattern and safe to share between processes.
        unsafe { &*(self.map.as_ptr() as *const Shared) }
    }

    pub fn snapshot(&self) -> Snapshot {
        let s = self.shared();
        let speaker = load(&s.speaker_db);
        Snapshot {
            frames: s.frames.load(Acquire),
            input_db: load(&s.input_db),
            level_db: load(&s.level_db),
            output_db: load(&s.output_db),
            vad: load(&s.vad),
            speaker_db: (!speaker.is_nan()).then_some(speaker),
            threshold_db: load(&s.threshold_db),
            open: s.open.load(Relaxed) != 0,
            bypassed: s.bypassed.load(Relaxed) != 0,
            instances: s.instances.load(Relaxed),
            activations: s.activations.load(Relaxed),
        }
    }

    /// Appends the history entries written since frame `from` (at most `HISTORY` of them)
    /// and returns the frame counter to pass next time.
    pub fn history_since(&self, from: u64, out: &mut Vec<Sample>) -> u64 {
        let s = self.shared();
        let now = s.frames.load(Acquire);
        let start = if now < from { now } else { from.max(now.saturating_sub(HISTORY as u64 - 1)) };
        out.extend((start..now).map(|i| Sample::unpack(s.history[(i % HISTORY as u64) as usize].load(Relaxed))));
        now
    }

    pub fn params(&self) -> Params {
        let s = self.shared();
        params_from_array(std::array::from_fn(|i| load(&s.params[i])))
    }

    pub fn send_params(&self, params: &Params) {
        let s = self.shared();
        for (slot, value) in s.params.iter().zip(params_to_array(params)) {
            store(slot, value);
        }
        s.control_seq.fetch_add(1, Release);
    }

    pub fn set_bypass(&self, bypass: bool) {
        let s = self.shared();
        s.bypass.store(bypass as u32, Relaxed);
        s.control_seq.fetch_add(1, Release);
    }

    pub fn bypass(&self) -> bool {
        self.shared().bypass.load(Relaxed) != 0
    }

    /// Forgets the learned voice: the running instance drops it, and with no instance running
    /// (PipeWire, nobody recording) the next one will not restore it either.
    pub fn request_reset(&self) {
        let s = self.shared();
        store(&s.speaker_db, f32::NAN);
        s.reset_seq.fetch_add(1, Release);
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let s = self.link.shared();
        let _ = s.instances.try_update(Relaxed, Relaxed, |n| n.checked_sub(1));
        let _ = s.publisher.compare_exchange(self.id, 0, Relaxed, Relaxed);
    }
}

#[derive(Debug, PartialEq)]
pub struct Commands {
    pub params: Option<Params>,
    pub bypass: Option<bool>,
    pub reset: bool,
}

/// The plugin side of the link. Requests that were already in the file when the plugin
/// started are ignored, so a stale window session cannot override the module's controls.
pub struct Feed {
    link: Link,
    control_seq: u32,
    reset_seq: u32,
    id: u32,
}

impl Feed {
    pub fn new(link: Link) -> Self {
        let s = link.shared();
        let (control_seq, reset_seq) = (s.control_seq.load(Acquire), s.reset_seq.load(Acquire));
        s.instances.fetch_add(1, Relaxed);
        let id = s.instance_seq.fetch_add(1, Relaxed).wrapping_add(1).max(1);
        Self { link, control_seq, reset_seq, id }
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    /// Whether this instance drives the meter: the first one, until it goes quiet.
    fn claim(&self) -> bool {
        let s = self.link.shared();
        let now = now_ms();
        let owner = s.publisher.load(Relaxed);
        if owner != self.id {
            let stale = owner == 0 || now.saturating_sub(s.publisher_ms.load(Relaxed)) > PUBLISHER_TIMEOUT_MS;
            if !stale || s.publisher.compare_exchange(owner, self.id, Relaxed, Relaxed).is_err() {
                return false;
            }
        }
        s.publisher_ms.store(now, Relaxed);
        true
    }

    /// The voice level the previous plugin instance had learned, if it is recent. PipeWire
    /// destroys the filter whenever nobody records, so without this every new recording
    /// would start by learning whoever speaks first, possibly a neighbour.
    pub fn remembered_speaker(&self, max_age: Duration) -> Option<f32> {
        let s = self.link.shared();
        let speaker = load(&s.speaker_db);
        let age = now_secs().saturating_sub(s.speaker_time.load(Relaxed));
        (!speaker.is_nan() && age <= max_age.as_secs()).then_some(speaker)
    }

    pub fn activated(&self) {
        self.link.shared().activations.fetch_add(1, Relaxed);
    }

    /// Publishes the module's own starting state so the window shows what is really running.
    pub fn announce(&mut self, params: &Params, bypass: bool) {
        let s = self.link.shared();
        for (slot, value) in s.params.iter().zip(params_to_array(params)) {
            store(slot, value);
        }
        s.bypass.store(bypass as u32, Relaxed);
        s.bypassed.store(bypass as u32, Relaxed);
        self.control_seq = s.control_seq.fetch_add(1, AcqRel).wrapping_add(1);
    }

    pub fn poll(&mut self) -> Commands {
        let s = self.link.shared();
        let mut commands = Commands { params: None, bypass: None, reset: false };
        let control = s.control_seq.load(Acquire);
        if control != self.control_seq {
            self.control_seq = control;
            commands.params = Some(self.link.params());
            commands.bypass = Some(s.bypass.load(Relaxed) != 0);
        }
        let reset = s.reset_seq.load(Acquire);
        if reset != self.reset_seq {
            self.reset_seq = reset;
            commands.reset = true;
        }
        commands
    }

    pub fn publish(&self, info: &FrameInfo, bypassed: bool) {
        if !self.claim() {
            return;
        }
        let s = self.link.shared();
        store(&s.input_db, info.input_db);
        store(&s.level_db, info.level_db);
        store(&s.output_db, info.output_db);
        store(&s.vad, info.vad);
        store(&s.speaker_db, info.speaker_db.unwrap_or(f32::NAN));
        s.speaker_time.store(now_secs(), Relaxed);
        store(&s.threshold_db, info.threshold_db);
        s.open.store(info.open as u32, Relaxed);
        s.bypassed.store(bypassed as u32, Relaxed);
        let frame = s.frames.load(Relaxed);
        s.history[(frame % HISTORY as u64) as usize].store(Sample { level_db: info.level_db, open: info.open }.pack(), Relaxed);
        s.frames.store(frame + 1, Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn temp_link(name: &str) -> (PathBuf, Link) {
        let path = env::temp_dir().join(format!("elitemic-test-{}-{name}.link", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let link = Link::open_at(&path).unwrap();
        (path, link)
    }

    fn info(level_db: f32, open: bool) -> FrameInfo {
        FrameInfo { vad: 0.9, input_db: level_db + 1.0, level_db, output_db: level_db, speaker_db: Some(-20.0), threshold_db: -32.0, open }
    }

    #[test]
    fn sample_packing_round_trips() {
        for (level, open) in [(-20.5, true), (-119.99, false), (0.0, true), (-250.0, false)] {
            let s = Sample::unpack(Sample { level_db: level, open }.pack());
            assert!((s.level_db - level.max(-200.0)).abs() < 0.006, "{level} -> {}", s.level_db);
            assert_eq!(s.open, open);
        }
    }

    #[test]
    fn fresh_file_starts_with_default_params_and_no_bypass() {
        let (path, link) = temp_link("fresh");
        assert_eq!(link.params(), Params::default());
        assert!(!link.bypass());
        assert_eq!(link.snapshot().frames, 0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn feed_sees_only_new_requests() {
        let (path, window) = temp_link("requests");
        window.request_reset();
        window.set_bypass(true);
        let mut feed = Feed::new(Link::open_at(&path).unwrap());
        assert_eq!(feed.poll(), Commands { params: None, bypass: None, reset: false });

        let params = Params { margin_db: 7.0, ..Params::default() };
        window.send_params(&params);
        window.request_reset();
        assert_eq!(feed.poll(), Commands { params: Some(params), bypass: Some(true), reset: true });
        assert_eq!(feed.poll(), Commands { params: None, bypass: None, reset: false });
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn announce_overrides_stale_window_state_without_triggering_itself() {
        let (path, window) = temp_link("announce");
        window.set_bypass(true);
        let mut feed = Feed::new(Link::open_at(&path).unwrap());
        let params = Params { floor_db: -50.0, ..Params::default() };
        feed.announce(&params, false);
        assert!(!window.bypass());
        assert_eq!(window.params(), params);
        assert_eq!(feed.poll().params, None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn publishes_levels_and_history() {
        let (path, window) = temp_link("history");
        let feed = Feed::new(Link::open_at(&path).unwrap());
        for i in 0..(HISTORY + 10) {
            feed.publish(&info(-((i % 50) as f32), i % 2 == 0), false);
        }
        let snap = window.snapshot();
        assert_eq!(snap.frames, HISTORY as u64 + 10);
        assert_eq!(snap.speaker_db, Some(-20.0));
        assert!(!snap.open);

        let mut out = Vec::new();
        let next = window.history_since(0, &mut out);
        assert_eq!(next, HISTORY as u64 + 10);
        assert_eq!(out.len(), HISTORY - 1);
        let last = HISTORY + 9;
        assert_eq!(*out.last().unwrap(), Sample { level_db: -((last % 50) as f32), open: last.is_multiple_of(2) });

        out.clear();
        feed.publish(&info(-5.0, true), false);
        assert_eq!(window.history_since(next, &mut out), next + 1);
        assert_eq!(out, vec![Sample { level_db: -5.0, open: true }]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn next_instance_remembers_a_recent_speaker_until_reset() {
        let (path, window) = temp_link("remember");
        let feed = Feed::new(Link::open_at(&path).unwrap());
        assert_eq!(feed.remembered_speaker(Duration::from_secs(60)), None);
        feed.publish(&info(-20.0, true), false);
        drop(feed);
        let feed = Feed::new(Link::open_at(&path).unwrap());
        assert_eq!(feed.remembered_speaker(Duration::from_secs(60)), Some(-20.0));
        window.shared().speaker_time.store(now_secs() - 120, Relaxed);
        assert_eq!(feed.remembered_speaker(Duration::from_secs(60)), None, "too old");
        feed.publish(&FrameInfo { speaker_db: None, ..info(-20.0, true) }, false);
        assert_eq!(feed.remembered_speaker(Duration::from_secs(60)), None, "forgotten");
        feed.publish(&info(-20.0, true), false);
        drop(feed);
        window.request_reset();
        let feed = Feed::new(Link::open_at(&path).unwrap());
        assert_eq!(feed.remembered_speaker(Duration::from_secs(60)), None, "reset while no instance was running");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn only_one_instance_publishes_until_it_stops() {
        let (path, window) = temp_link("publisher");
        let first = Feed::new(Link::open_at(&path).unwrap());
        let second = Feed::new(Link::open_at(&path).unwrap());
        first.publish(&info(-20.0, true), false);
        second.publish(&info(-40.0, false), false);
        assert_eq!(window.snapshot().frames, 1);
        assert_eq!(window.snapshot().level_db, -20.0);
        drop(first);
        second.publish(&info(-40.0, false), false);
        assert_eq!(window.snapshot().frames, 2);
        let third = Feed::new(Link::open_at(&path).unwrap());
        window.shared().publisher_ms.store(now_ms() - 2 * PUBLISHER_TIMEOUT_MS, Relaxed);
        third.publish(&info(-30.0, true), false);
        assert_eq!(window.snapshot().level_db, -30.0, "takes over from a silent publisher");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn missing_speaker_reads_as_none() {
        let (path, window) = temp_link("speaker");
        let feed = Feed::new(Link::open_at(&path).unwrap());
        feed.publish(&FrameInfo { speaker_db: None, ..info(-30.0, false) }, true);
        let snap = window.snapshot();
        assert_eq!(snap.speaker_db, None);
        assert!(snap.bypassed);
        std::fs::remove_file(path).unwrap();
    }
}
