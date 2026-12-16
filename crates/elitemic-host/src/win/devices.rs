//! Capture endpoints through MMDevice, the default-device switch, and a silent recorder that
//! keeps the filter running while the window is open.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result};
use windows::core::HSTRING;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Endpoint {
    /// MMDevice id, `{0.0.1.00000000}.{guid}`.
    pub id: String,
    pub name: String,
}

/// The `{guid}` part of an endpoint id: the endpoint's key under MMDevices\Audio\Capture.
pub fn endpoint_guid(id: &str) -> &str {
    id.rsplit_once('.').map_or(id, |(_, guid)| guid)
}

pub struct Com;

impl Com {
    pub fn init() -> Com {
        // Already-initialised threads (any model) are fine for the calls made here.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.context("MMDeviceEnumerator")
}

fn id_of(device: &IMMDevice) -> Result<String> {
    let id = unsafe { device.GetId() }?;
    let text = unsafe { id.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(id.0 as *const _)) };
    Ok(text)
}

fn name_of(device: &IMMDevice) -> Option<String> {
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }.ok()?;
    let mut value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.ok()?;
    let text = unsafe { PropVariantToStringAlloc(&value) }.ok().map(|p| {
        let s = unsafe { p.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    });
    let _ = unsafe { PropVariantClear(&mut value) };
    text
}

/// Active capture endpoints.
pub fn microphones() -> Result<Vec<Endpoint>> {
    let _com = Com::init();
    let collection = unsafe { enumerator()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }?;
    let mut out = Vec::new();
    for i in 0..unsafe { collection.GetCount() }? {
        let device = unsafe { collection.Item(i) }?;
        let id = id_of(&device)?;
        let name = name_of(&device).unwrap_or_else(|| id.clone());
        out.push(Endpoint { id, name });
    }
    Ok(out)
}

fn process_name(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len) };
    let _ = unsafe { CloseHandle(process) };
    ok.ok()?;
    let path = String::from_utf16_lossy(&buffer[..len as usize]);
    Some(path.rsplit('\\').next().unwrap_or(&path).to_string())
}

/// Programs other than EliteMic that record from any microphone right now (an EliteSIP call,
/// the trainer). Restarting the audio services would cut them off.
pub fn recording_processes() -> Vec<String> {
    use windows::core::Interface;
    let _com = Com::init();
    let mut names = Vec::new();
    let Ok(devices) = enumerator().and_then(|e| Ok(unsafe { e.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }?)) else { return names };
    for i in 0..unsafe { devices.GetCount() }.unwrap_or(0) {
        let Ok(device) = (unsafe { devices.Item(i) }) else { continue };
        let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else { continue };
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else { continue };
        for j in 0..unsafe { sessions.GetCount() }.unwrap_or(0) {
            let Ok(control) = (unsafe { sessions.GetSession(j) }) else { continue };
            if unsafe { control.GetState() }.ok() != Some(AudioSessionStateActive) {
                continue;
            }
            let Some(pid) = control.cast::<IAudioSessionControl2>().ok().and_then(|c| unsafe { c.GetProcessId() }.ok()).filter(|p| *p != 0) else { continue };
            let name = process_name(pid).unwrap_or_else(|| format!("pid {pid}"));
            if !name.to_ascii_lowercase().starts_with("elitemic") && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The capture endpoint applications get by default (console role), if any.
pub fn default_microphone() -> Option<String> {
    let _com = Com::init();
    let device = unsafe { enumerator().ok()?.GetDefaultAudioEndpoint(eCapture, eConsole) }.ok()?;
    id_of(&device).ok()
}

/// Undocumented but stable since Vista; every "set default device" tool uses it. Only
/// `SetDefaultEndpoint` is called, the slots before it just keep the vtable layout.
#[allow(non_snake_case)]
mod policy {
    use anyhow::{Context, Result};
    use windows::core::{interface, IUnknown, IUnknown_Vtbl, GUID, HRESULT, HSTRING, PCWSTR};
    use windows::Win32::Media::Audio::{eConsole, eMultimedia, ERole};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    use super::Com;

    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self) -> HRESULT;
        fn GetDeviceFormat(&self) -> HRESULT;
        fn ResetDeviceFormat(&self) -> HRESULT;
        fn SetDeviceFormat(&self) -> HRESULT;
        fn GetProcessingPeriod(&self) -> HRESULT;
        fn SetProcessingPeriod(&self) -> HRESULT;
        fn GetShareMode(&self) -> HRESULT;
        fn SetShareMode(&self) -> HRESULT;
        fn GetPropertyValue(&self) -> HRESULT;
        fn SetPropertyValue(&self) -> HRESULT;
        fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
    }

    const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    /// Makes `id` the default microphone for the console and multimedia roles, so the trainer
    /// records it. The communications role stays as it is: it belongs to EliteSIP and other
    /// softphones, which choose their own headset.
    pub fn set_default_microphone(id: &str) -> Result<()> {
        let _com = Com::init();
        let policy: IPolicyConfig = unsafe { CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }.context("PolicyConfigClient")?;
        let id = HSTRING::from(id);
        for role in [eConsole, eMultimedia] {
            unsafe { policy.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role) }.ok().context("SetDefaultEndpoint")?;
        }
        Ok(())
    }
}
pub use policy::set_default_microphone;

/// Records from a microphone and throws the audio away. Windows only runs capture effects
/// while somebody records, and the window's meter needs them running.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn start(id: &str) -> Recorder {
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, id) = (stop.clone(), id.to_string());
        let thread = thread::spawn(move || {
            let _ = record(&id, &flag);
        });
        Recorder { stop, thread: Some(thread) }
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn record(id: &str, stop: &AtomicBool) -> Result<()> {
    let _com = Com::init();
    let device = unsafe { enumerator()?.GetDevice(&HSTRING::from(id)) }?;
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }?;
    let format = unsafe { client.GetMixFormat() }?;
    let result = unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, format, None) };
    unsafe { CoTaskMemFree(Some(format as *const _)) };
    result?;
    let capture: IAudioCaptureClient = unsafe { client.GetService() }?;
    unsafe { client.Start() }?;
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(50));
        while unsafe { capture.GetNextPacketSize() }? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
            unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }?;
            unsafe { capture.ReleaseBuffer(frames) }?;
        }
    }
    let _ = unsafe { client.Stop() };
    Ok(())
}

/// What a short test recording showed, see `probe`.
#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    /// Windows created the filter for the stream.
    Loaded,
    /// The recording ran, the filter was not asked for.
    NotLoaded,
    /// Could not tell (no link file, the microphone could not be recorded...).
    Unknown(String),
}

/// Records from the microphone for a moment, the way an ordinary application does, and watches
/// the filter's activation counter in the link file: the only proof that Windows loads the
/// filter on this endpoint.
pub fn probe(id: &str) -> Probe {
    let Ok(link) = crate::link::Link::open() else { return Probe::Unknown("no link file".into()) };
    let count = || link.snapshot().activations;
    let before = count();
    thread::sleep(Duration::from_millis(400));
    if count() != before {
        return Probe::Unknown("another recording started at the same moment".into());
    }
    let stop = AtomicBool::new(false);
    let result = thread::scope(|scope| {
        let recording = scope.spawn(|| record(id, &stop));
        for _ in 0..30 {
            if recording.is_finished() || count() != before {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        stop.store(true, Ordering::Relaxed);
        recording.join()
    });
    match result {
        Ok(_) if count() != before => Probe::Loaded,
        Ok(Ok(())) => Probe::NotLoaded,
        Ok(Err(error)) => Probe::Unknown(format!("cannot record: {error:#}")),
        Err(_) => Probe::Unknown("the test recording crashed".into()),
    }
}
