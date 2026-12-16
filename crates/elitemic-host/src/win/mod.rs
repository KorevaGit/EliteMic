//! Windows: the filter is an audio processing object (APO) registered on the headset
//! microphone itself, the way Equalizer APO works. No virtual device and no driver: every
//! application that records the microphone, the trainer included, gets the filtered sound.

mod devices;
mod diagnose;
mod reg;
mod system;
mod verify;

use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Context, Result};

pub use devices::{default_microphone, endpoint_guid, recording_processes, set_default_microphone, Recorder};
pub use diagnose::{gui_log, report, reveal, save_report};
pub use system::{is_elevated, restart_audio};

use crate::apo_plan::{self, Mode, Op, APO_CLSID, TOUCHED};
use crate::link::Link;
use reg::{Access, Key, Value};

pub const SOURCE: &str = "EliteMic";
pub const APO_DLL: &str = "elitemic_apo.dll";

const CAPTURE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
const BACKUP: &str = r"SOFTWARE\EliteMic\Backup";
const ABSENT: &str = "EliteMic.Absent";
/// `HKLM\SOFTWARE\EliteMic`, value `PendingRestart`: effects were written while somebody
/// recorded, so Windows audio still has to be restarted to load them.
const STATE: &str = r"SOFTWARE\EliteMic";
const PENDING_RESTART: &str = "PendingRestart";
/// Scheduled task (SYSTEM) that puts the filter on new microphones; users may run it.
pub const ATTACH_TASK: &str = r"EliteMic\Attach";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicState {
    On,
    Off,
    Inconsistent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Microphone {
    /// MMDevice endpoint id.
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Install {
    pub guid: String,
    pub slot: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: MicState,
    pub microphones: Vec<Microphone>,
    /// The filtered microphone the trainer records: the default one when it is filtered,
    /// otherwise the first filtered one.
    pub master: Option<String>,
    pub default_source: Option<String>,
    /// DLL registered for the APO class, and whether it exists.
    pub dll: Option<PathBuf>,
    pub installs: Vec<Install>,
    /// Endpoints (`{guid}`) where the filter is registered but Windows does not load it.
    pub not_loaded: Vec<String>,
}

impl Status {
    /// The filter is written on the microphone the trainer records, yet a test recording
    /// showed that Windows does not run it there.
    pub fn master_not_loaded(&self) -> bool {
        self.master.as_deref().is_some_and(|id| self.not_loaded.iter().any(|g| endpoint_guid(id).eq_ignore_ascii_case(g)))
    }

    /// Whether the filter sits on this microphone (endpoint id).
    pub fn is_filtered(&self, id: &str) -> bool {
        self.installs.iter().any(|i| endpoint_guid(id).eq_ignore_ascii_case(&i.guid))
    }

    /// Whether the trainer, recording the default microphone, records through the filter.
    pub fn is_default(&self) -> bool {
        self.master.is_some() && self.master == self.default_source
    }
}

fn fx_path(guid: &str) -> String {
    format!(r"{CAPTURE}\{guid}\FxProperties")
}

fn clsid_path() -> String {
    format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID}")
}

fn registered_dll() -> Option<PathBuf> {
    Key::open(&format!(r"{}\InprocServer32", clsid_path()), Access::Read).ok().flatten()?.get_string("").map(PathBuf::from)
}

fn installs() -> Vec<Install> {
    let Ok(Some(capture)) = Key::open(CAPTURE, Access::Read) else { return Vec::new() };
    capture
        .subkeys()
        .into_iter()
        .filter_map(|guid| {
            let fx = Key::open(&fx_path(&guid), Access::Read).ok().flatten()?;
            let slot = apo_plan::installed_slot(|name| values(&fx, name))?;
            Some(Install { guid, slot })
        })
        .collect()
}

pub fn status() -> Result<Status> {
    let microphones: Vec<Microphone> =
        devices::microphones()?.into_iter().map(|e| Microphone { name: e.id, description: e.name }).collect();
    let installs = installs();
    let dll = registered_dll();
    let filtered = |id: &str| installs.iter().any(|i| endpoint_guid(id).eq_ignore_ascii_case(&i.guid));
    let default_source = default_microphone();
    let master = default_source.clone().filter(|d| filtered(d)).or_else(|| microphones.iter().find(|m| filtered(&m.name)).map(|m| m.name.clone()));
    let state = match (installs.len(), &master, dll.as_ref().is_some_and(|d| d.is_file())) {
        (0, _, _) => MicState::Off,
        (_, Some(_), true) => MicState::On,
        _ => MicState::Inconsistent,
    };
    Ok(Status { state, microphones, master, default_source, dll, installs, not_loaded: verify::not_loaded() })
}

pub fn find_dll(explicit: Option<&Path>) -> Result<PathBuf> {
    let candidate = match explicit {
        Some(path) => path.to_path_buf(),
        None => env::current_exe()?.parent().ok_or_else(|| anyhow!("no exe directory"))?.join(APO_DLL),
    };
    candidate.canonicalize().map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))).with_context(|| format!("{} not found", candidate.display()))
}

/// COM class and APO registration, as the WDK's SYSVAD sample INF writes it.
fn register(dll: &Path) -> Result<()> {
    let class = Key::create(&clsid_path(), false)?;
    class.set("", &Value::string("EliteMic APO"))?;
    let server = Key::create(&format!(r"{}\InprocServer32", clsid_path()), false)?;
    server.set("", &Value::string(&dll.to_string_lossy()))?;
    server.set("ThreadingModel", &Value::string("Both"))?;
    let apo = Key::create(&format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{APO_CLSID}"), false)?;
    apo.set("FriendlyName", &Value::string("EliteMic"))?;
    apo.set("Copyright", &Value::string("EliteMic contributors"))?;
    for (name, value) in [
        ("MajorVersion", 1),
        ("MinorVersion", 0),
        ("Flags", 0x0000_000e),
        ("MinInputConnections", 1),
        ("MaxInputConnections", 1),
        ("MinOutputConnections", 1),
        ("MaxOutputConnections", 1),
        ("MaxInstances", u32::MAX),
        ("NumAPOInterfaces", 1),
    ] {
        apo.set(name, &Value::dword(value))?;
    }
    apo.set("APOInterface0", &Value::string("{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}"))?;
    Ok(())
}

pub fn unregister() -> Result<()> {
    reg::delete_tree(&clsid_path())?;
    reg::delete_tree(&format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{APO_CLSID}"))?;
    Ok(())
}

/// The shared folder for the link file and the APO log: audiodg.exe runs as LOCAL SERVICE
/// with a write-restricted token, the window as the user.
fn prepare_data_dir() -> Result<()> {
    let dir = crate::data_dir();
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let mut icacls = Command::new("icacls");
    icacls.arg(&dir);
    for sid in ["*S-1-5-19", "*S-1-5-32-545", "*S-1-5-33"] {
        icacls.args(["/grant", &format!("{sid}:(OI)(CI)M")]);
    }
    let out = icacls.creation_flags(CREATE_NO_WINDOW).output().context("icacls")?;
    if !out.status.success() {
        bail!("icacls failed: {}", String::from_utf8_lossy(&out.stdout));
    }
    Link::open().context("create the link file")?;
    crate::calls::Calls::open().context("create the calls file")?;
    Ok(())
}

fn multi_strings(names: &[&str]) -> Value {
    let mut data: Vec<u8> = names.iter().flat_map(|n| n.encode_utf16().chain([0])).flat_map(u16::to_le_bytes).collect();
    data.extend([0, 0]);
    Value { kind: 7, data }
}

fn parse_multi(value: &Value) -> Vec<String> {
    let wide: Vec<u16> = value.data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    wide.split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

/// InprocServer32 of an effect, and its name for the message.
fn effect_info(clsid: &str) -> (Option<String>, Option<String>) {
    let dll = Key::open(&format!(r"SOFTWARE\Classes\CLSID\{clsid}\InprocServer32"), Access::Read).ok().flatten().and_then(|k| k.get_string(""));
    let name = Key::open(&format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{clsid}"), Access::Read)
        .ok()
        .flatten()
        .and_then(|k| k.get_string("FriendlyName"))
        .or_else(|| Key::open(&format!(r"SOFTWARE\Classes\CLSID\{clsid}"), Access::Read).ok().flatten().and_then(|k| k.get_string("")));
    (dll, name)
}

fn values(fx: &Key, name: &str) -> Vec<String> {
    fx.get(name).ok().flatten().map(|v| parse_multi(&v)).unwrap_or_default()
}

/// Composite effect lists need Windows 11 (build 22000+).
fn has_composite_fx() -> bool {
    Key::open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", Access::Read)
        .ok()
        .flatten()
        .and_then(|k| k.get_string("CurrentBuildNumber"))
        .and_then(|b| b.trim().parse::<u32>().ok())
        .is_some_and(|b| b >= 22000)
}

/// What to write on an endpoint: EliteMic in place of Windows' own effects, or after the
/// driver's (Realtek...). Waves MaxxAudio crashed audiodg on EliteSIP seats, so it is left alone.
fn plan(fx: &Key, mode: Mode) -> Result<Vec<Op>> {
    let ops = apo_plan::install_ops(mode, |name| fx.get(name).ok().flatten().is_some());
    let mut foreign = apo_plan::foreign_effects(&ops, |name| values(fx, name), |c| effect_info(c).0);
    // Windows 11 ships more effects of its own than the two classic DLLs (voice clarity...):
    // anything in System32 that Microsoft made gives way to EliteMic like those do.
    foreign.retain(|f| !f.dll.as_deref().is_some_and(is_windows_own));
    if foreign.is_empty() {
        return Ok(ops);
    }
    let names: Vec<String> = foreign.iter().map(|f| effect_info(&f.clsid).1.unwrap_or_else(|| f.clsid.clone())).collect();
    let waves = foreign.iter().zip(&names).any(|(f, n)| {
        let text = format!("{} {n}", f.dll.as_deref().unwrap_or_default()).to_ascii_lowercase();
        text.contains("maxxaudio") || text.contains("waves")
    });
    if waves {
        bail!("the microphone has Waves MaxxAudio effects ({}); EliteMic stays off them (audiodg crashed with both)", names.join(", "));
    }
    let chained = apo_plan::chain_ops(|name| values(fx, name)).ok_or_else(|| anyhow!("the driver's effects ({}) take every slot", names.join(", ")))?;
    let composite = chained.iter().any(|op| matches!(op, Op::SetMultiString(n, _) if apo_plan::COMPOSITES.contains(n)));
    if composite && !has_composite_fx() {
        bail!("the microphone has the driver's own effects ({}); adding EliteMic next to them needs Windows 11", names.join(", "));
    }
    Ok(chained)
}

fn is_windows_own(dll: &str) -> bool {
    apo_plan::in_system32(dll) && system::file_company(dll).is_some_and(|c| c.to_ascii_lowercase().contains("microsoft"))
}

/// "Audio enhancements: Off" in the sound settings: Windows then loads no effect at all.
fn enhancements_off(fx: &Key) -> bool {
    match fx.get(apo_plan::DISABLE_ENHANCEMENTS) {
        Ok(Some(value)) => match value.as_dword() {
            Some(number) => number != 0,
            // A serialized PROPVARIANT: eight bytes of header, then the number.
            None => value.data.get(8..12).is_some_and(|b| b.iter().any(|x| *x != 0)),
        },
        _ => false,
    }
}

/// Why EliteMic cannot go on the microphone `id`, if it cannot (read-only, no admin rights).
pub fn blocker(id: &str) -> Option<String> {
    let fx = Key::open(&fx_path(endpoint_guid(id)), Access::Read).ok().flatten()?;
    plan(&fx, Mode::Lfx).err().map(|e| format!("{e:#}"))
}

fn install(guid: &str, mode: Mode) -> Result<()> {
    let backup_path = format!(r"{BACKUP}\{guid}");
    let fx = Key::create(&fx_path(guid), true).with_context(|| format!("open {}", fx_path(guid)))?;
    let ops = plan(&fx, mode)?;
    if Key::open(&backup_path, Access::Read)?.is_none() {
        let backup = Key::create(&backup_path, false)?;
        let mut absent = Vec::new();
        for name in TOUCHED {
            match fx.get(name)? {
                Some(value) => backup.set(name, &value)?,
                None => absent.push(name),
            }
        }
        backup.set(ABSENT, &multi_strings(&absent))?;
    }
    for op in ops {
        match op {
            Op::SetString(name, value) => fx.set(name, &Value::string(&value))?,
            Op::SetMultiString(name, list) => fx.set(name, &multi_strings(&list.iter().map(String::as_str).collect::<Vec<_>>()))?,
            Op::Delete(name) => fx.delete(name)?,
        }
    }
    Ok(())
}

/// Puts the endpoint's original effects back. Returns whether anything was ours.
fn restore(guid: &str) -> Result<bool> {
    let backup_path = format!(r"{BACKUP}\{guid}");
    let backup = Key::open(&backup_path, Access::Read)?;
    let fx_exists = Key::open(&fx_path(guid), Access::Read)?.is_some();
    if backup.is_none() && !fx_exists {
        return Ok(false);
    }
    let fx = Key::create(&fx_path(guid), true)?;
    let ours = apo_plan::installed_slot(|name| values(&fx, name)).is_some();
    match &backup {
        Some(backup) => {
            let absent = backup.get(ABSENT)?.map(|v| parse_multi(&v)).unwrap_or_default();
            for name in TOUCHED {
                match backup.get(name)? {
                    Some(value) => fx.set(name, &value)?,
                    None if absent.iter().any(|a| a == name) => fx.delete(name)?,
                    None => {}
                }
            }
        }
        None => {
            for slot in apo_plan::SLOTS {
                if fx.get_string(slot).is_some_and(|v| apo_plan::is_ours(&v)) {
                    fx.delete(slot)?;
                }
            }
            for slot in apo_plan::COMPOSITES {
                let list = values(&fx, slot);
                if list.iter().any(|v| apo_plan::is_ours(v)) {
                    let rest: Vec<&str> = list.iter().map(String::as_str).filter(|v| !apo_plan::is_ours(v)).collect();
                    if rest.is_empty() { fx.delete(slot)? } else { fx.set(slot, &multi_strings(&rest))? }
                }
            }
        }
    }
    drop(backup);
    reg::delete_tree(&backup_path)?;
    Ok(ours)
}

fn endpoints_with_traces() -> Vec<String> {
    let mut guids: Vec<String> = installs().into_iter().map(|i| i.guid).collect();
    if let Ok(Some(backups)) = Key::open(BACKUP, Access::Read) {
        guids.extend(backups.subkeys());
    }
    guids.sort_by_key(|g| g.to_ascii_lowercase());
    guids.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    guids
}

/// Restarting the audio services drops every open stream; never do it under a running call.
fn ensure_nobody_records() -> Result<()> {
    let busy = devices::recording_processes();
    if !busy.is_empty() {
        bail!("the microphone is in use by {} (a call or a recording); restarting Windows audio now would cut it off. Try again when it is free", busy.join(", "));
    }
    Ok(())
}

fn require_admin() -> Result<()> {
    if !is_elevated() {
        bail!("administrator rights are required (run elevated)");
    }
    system::enable_backup_privileges()
}

pub struct OnOptions<'a> {
    /// Endpoint id or `{guid}`; defaults to the default microphone.
    pub source: Option<&'a str>,
    pub dll: Option<&'a Path>,
    pub mode: Mode,
    /// Restart the audio services so the change takes effect now.
    pub restart: bool,
}

/// Puts the filter on one microphone (taking it off any other) and returns its endpoint id.
pub fn on(options: &OnOptions) -> Result<String> {
    require_admin()?;
    if options.restart {
        ensure_nobody_records()?;
    }
    let dll = find_dll(options.dll)?;
    let microphones = devices::microphones()?;
    let wanted = |m: &&devices::Endpoint| options.source.is_some_and(|s| m.id.eq_ignore_ascii_case(s) || endpoint_guid(&m.id).eq_ignore_ascii_case(s));
    let target = microphones
        .iter()
        .find(wanted)
        .or_else(|| default_microphone().and_then(|d| microphones.iter().find(|m| m.id == d)))
        .or(microphones.first())
        .ok_or_else(|| anyhow!("no microphone found"))?
        .clone();
    register(&dll)?;
    prepare_data_dir()?;
    for guid in endpoints_with_traces() {
        restore(&guid)?;
    }
    verify::forget_all()?;
    install(endpoint_guid(&target.id), options.mode)?;
    if options.restart {
        restart_audio().context("restart the audio services")?;
    }
    Ok(target.id)
}

#[derive(Debug, Default)]
pub struct AllReport {
    /// Microphones the filter was put on now.
    pub added: Vec<String>,
    /// Microphones left alone, with the reason (vendor effects).
    pub skipped: Vec<(String, String)>,
    pub restarted: bool,
    /// Windows audio still has to be restarted (somebody records); the next run does it.
    pub pending: bool,
    /// Microphones on which Windows does not load the filter in any slot.
    pub failed: Vec<String>,
    /// What else happened (slot changes, checks that could not be made).
    pub notes: Vec<String>,
}

/// Puts the filter on every microphone that has no vendor effects, leaving the ones that
/// already have it untouched. Restarts Windows audio only when something changed (or a
/// previous run left a restart pending) and nobody records; otherwise the restart waits for
/// the next run. Run by the installer and the SYSTEM task `EliteMic\Attach`.
/// `reload`: the DLL was replaced in place (an update), so Windows audio must load it again.
pub fn on_all(dll: Option<&Path>, mode: Mode, restart: bool, reload: bool) -> Result<AllReport> {
    require_admin()?;
    let dll = find_dll(dll)?;
    let dll_changed = registered_dll().is_none_or(|d| !d.as_os_str().eq_ignore_ascii_case(dll.as_os_str()));
    register(&dll)?;
    prepare_data_dir()?;
    let mut report = AllReport::default();
    let microphones = devices::microphones()?;
    let mut enabled = false;
    for mic in &microphones {
        let guid = endpoint_guid(&mic.id);
        let fx = Key::open(&fx_path(guid), Access::Read)?;
        if let Some(fx) = fx.filter(|fx| apo_plan::installed_slot(|name| values(fx, name)).is_some()) {
            // Somebody switched "audio enhancements" off after the install: the filter is
            // written but Windows skips it.
            if enhancements_off(&fx) {
                Key::create(&fx_path(guid), true)?.delete(apo_plan::DISABLE_ENHANCEMENTS)?;
                report.notes.push(format!("{}: audio enhancements were off, switched back on", mic.name));
                enabled = true;
            }
            continue;
        }
        match install(guid, mode) {
            Ok(()) => report.added.push(mic.name.clone()),
            Err(error) => report.skipped.push((mic.name.clone(), format!("{error:#}"))),
        }
    }
    let state = Key::create(STATE, false)?;
    let pending = state.get(PENDING_RESTART)?.is_some();
    if restart && (pending || reload || dll_changed || enabled || !report.added.is_empty()) {
        if devices::recording_processes().is_empty() {
            restart_audio().context("restart the audio services")?;
            state.delete(PENDING_RESTART)?;
            report.restarted = true;
        } else {
            state.set(PENDING_RESTART, &Value::dword(1))?;
            report.pending = true;
        }
    }
    if restart && !report.pending && devices::recording_processes().is_empty() {
        if report.restarted {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        verify::verify(&microphones, mode, &mut report)?;
    }
    Ok(report)
}

/// Asks the SYSTEM task to put the filter on new microphones; no administrator rights needed.
pub fn request_attach() -> Result<()> {
    let out = Command::new("schtasks").args(["/Run", "/TN", ATTACH_TASK]).creation_flags(CREATE_NO_WINDOW).output().context("schtasks")?;
    if !out.status.success() {
        bail!("the EliteMic task is not installed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Takes the filter off every microphone; returns how many endpoints were restored.
pub fn off(restart: bool) -> Result<usize> {
    require_admin()?;
    if restart && !endpoints_with_traces().is_empty() {
        ensure_nobody_records()?;
    }
    let mut count = 0;
    for guid in endpoints_with_traces() {
        count += restore(&guid)? as usize;
    }
    verify::forget_all()?;
    if restart && count > 0 {
        restart_audio().context("restart the audio services")?;
    }
    Ok(count)
}

/// Runs `elitemic.exe` with `args` as administrator (UAC prompt unless already elevated) and
/// waits. The child writes its error, if any, to a report file because an elevated process
/// cannot share our console.
pub fn run_elevated(args: &[&str]) -> Result<()> {
    let exe = env::current_exe()?.parent().ok_or_else(|| anyhow!("no exe directory"))?.join("elitemic.exe");
    let report = env::temp_dir().join(format!("elitemic-report-{}.txt", std::process::id()));
    let _ = fs::remove_file(&report);
    let mut all: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    all.extend(["--report".into(), report.to_string_lossy().into_owned()]);
    let code = if is_elevated() {
        Command::new(&exe).args(&all).creation_flags(CREATE_NO_WINDOW).status().with_context(|| format!("run {}", exe.display()))?.code().unwrap_or(1) as u32
    } else {
        system::shell_runas(&exe, &all)?
    };
    let detail = fs::read_to_string(&report).unwrap_or_default();
    let _ = fs::remove_file(&report);
    if code != 0 {
        bail!("{}", if detail.trim().is_empty() { format!("elitemic.exe exited with code {code}") } else { detail.trim().to_string() });
    }
    Ok(())
}
