use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::Duration;

use elitemic_dsp::{DeviceProcessor, Params, Processor};
use elitemic_host::calls::{self, Calls};
use elitemic_host::link::{Feed, Link};
use windows::core::{implement, Interface, Ref, Result, BOOL, GUID, HRESULT, IUnknown};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_INVALIDARG, E_POINTER, HANDLE, S_FALSE};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::System::Com::{CoTaskMemAlloc, IClassFactory, IClassFactory_Impl};

use crate::log::log;

/// `elitemic_host::apo_plan::APO_CLSID`.
const CLSID: GUID = GUID::from_u128(0x2734462c_ebcf_4273_98ed_d9cf13a0a02d);
const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
/// How long a learned voice survives with no stream open (recording paused).
const REMEMBER_FOR: Duration = Duration::from_secs(20 * 60);
/// AUDIO_SIGNALPROCESSINGMODE_COMMUNICATIONS / _RAW (ksmedia.h): a softphone's stream. EliteSIP
/// runs its own noise suppressor there; the gate on top of it cut syllables in calls.
const MODE_COMMUNICATIONS: GUID = GUID::from_u128(0x98951333_b9cd_48b1_a0a3_ff40682d73f7);
const MODE_RAW: GUID = GUID::from_u128(0x9e90ea20_b493_4fd1_a1a8_7e1361a956cf);

/// `APOInitSystemEffects2` with the interface pointers as raw pointers: only the mode is read.
#[repr(C)]
struct InitSystemEffects2 {
    base: APOInitBaseStruct,
    endpoint_properties: *mut c_void,
    system_effects_properties: *mut c_void,
    reserved: *mut c_void,
    device_collection: *mut c_void,
    software_io_device: u32,
    software_io_connector: u32,
    mode: GUID,
    discovery_only: BOOL,
}
// audioenginebaseapo.h layout on x64: AudioProcessingMode at 64, 88 bytes in all.
const _: () = assert!(std::mem::offset_of!(InitSystemEffects2, mode) == 64 && size_of::<InitSystemEffects2>() == 88);

struct Running {
    device: DeviceProcessor,
    /// The user's switch from the window.
    bypass: bool,
    /// EliteSIP's call signal, last seen value.
    in_call: bool,
}

#[derive(Default)]
struct State {
    feed: Option<Feed>,
    calls: Option<Calls>,
    /// Between LockForProcess and UnlockForProcess.
    locked: bool,
    /// The filter; none while locked on a format it cannot process (audio passes through).
    running: Option<Running>,
}

impl State {
    fn process(&mut self, buffer: &mut [f32]) {
        let Some(running) = self.running.as_mut() else { return };
        if let Some(feed) = self.feed.as_mut() {
            let commands = feed.poll();
            if let Some(params) = commands.params {
                running.device.processor.set_params(params);
            }
            if let Some(bypass) = commands.bypass {
                running.bypass = bypass;
                running.device.processor.set_bypass(bypass || running.in_call);
            }
            if commands.reset {
                running.device.processor.forget_speaker();
            }
        }
        let in_call = self.calls.as_ref().is_some_and(|c| c.active_at(calls::now_ms()));
        if in_call != running.in_call {
            running.in_call = in_call;
            running.device.processor.set_bypass(running.bypass || in_call);
        }
        let (feed, bypass) = (&self.feed, running.bypass || in_call);
        running.device.process(buffer, |info| {
            if let Some(feed) = feed {
                feed.publish(info, bypass);
            }
        });
    }
}

#[implement(IAudioProcessingObject, IAudioProcessingObjectRT, IAudioProcessingObjectConfiguration, IAudioSystemEffects2)]
struct Apo {
    state: Mutex<State>,
    /// Channel count of the locked format, readable without the lock.
    channels: AtomicU32,
    /// Bytes per frame of the locked format, for copying any format through.
    frame_bytes: AtomicU32,
    /// Set after a panic: from then on the audio passes through untouched.
    broken: AtomicBool,
    /// A communications (softphone) stream: never filtered, does not drive the meter.
    passthrough: AtomicBool,
}

fn format_of(media: &IAudioMediaType) -> Result<UNCOMPRESSEDAUDIOFORMAT> {
    let mut format = UNCOMPRESSEDAUDIOFORMAT::default();
    unsafe { media.GetUncompressedAudioFormat(&mut format) }?;
    Ok(format)
}

fn describe(f: &UNCOMPRESSEDAUDIOFORMAT) -> String {
    let kind = if f.guidFormatType == IEEE_FLOAT { "float".to_string() } else { format!("{:?}", f.guidFormatType) };
    format!("{kind} {}ch {}bit/{}B {} Hz mask {:#x}", f.dwSamplesPerFrame, f.dwValidBitsPerSample, f.dwBytesPerSampleContainer, f.fFramesPerSecond, f.dwChannelMask)
}

fn usable(f: &UNCOMPRESSEDAUDIOFORMAT) -> bool {
    f.guidFormatType == IEEE_FLOAT && f.dwBytesPerSampleContainer == 4 && (1..=32).contains(&f.dwSamplesPerFrame) && (8000.0..=384_000.0).contains(&f.fFramesPerSecond)
}

/// In-place filter: the format on the other side must be identical. Formats the filter cannot
/// process are still accepted and passed through untouched: a refusal leaves the engine
/// without a capture graph, and every application reports the microphone as busy.
fn check_format(opposite: Ref<IAudioMediaType>, requested: Ref<IAudioMediaType>, side: &str) -> Result<IAudioMediaType> {
    let media = requested.ok()?;
    let format = format_of(media)?;
    let matches = match opposite.as_ref() {
        Some(other) => {
            let other = format_of(other)?;
            other.dwSamplesPerFrame == format.dwSamplesPerFrame
                && other.fFramesPerSecond == format.fFramesPerSecond
                && other.guidFormatType == format.guidFormatType
                && other.dwBytesPerSampleContainer == format.dwBytesPerSampleContainer
        }
        None => true,
    };
    if !matches || format.dwSamplesPerFrame == 0 || format.dwBytesPerSampleContainer == 0 {
        log(format_args!("{side} format rejected: {}", describe(&format)));
        return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
    }
    if !usable(&format) {
        log(format_args!("{side} format {} accepted, passed through unfiltered", describe(&format)));
    }
    Ok(media.clone())
}

fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut out = [0u16; N];
    for (slot, c) in out.iter_mut().take(N - 1).zip(text.encode_utf16()) {
        *slot = c;
    }
    out
}

impl IAudioProcessingObject_Impl for Apo_Impl {
    fn Reset(&self) -> Result<()> {
        if let Some(running) = self.state.lock().unwrap_or_else(|e| e.into_inner()).running.as_mut() {
            running.device.processor.restart();
        }
        Ok(())
    }

    fn GetLatency(&self) -> Result<i64> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(state.running.as_ref().map_or(100_000, |r| r.device.latency_frames() as i64 * 10_000_000 / r.device.rate() as i64))
    }

    fn GetRegistrationProperties(&self) -> Result<*mut APO_REG_PROPERTIES> {
        let props = unsafe { CoTaskMemAlloc(size_of::<APO_REG_PROPERTIES>()) } as *mut APO_REG_PROPERTIES;
        if props.is_null() {
            return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
        }
        unsafe {
            props.write(APO_REG_PROPERTIES {
                clsid: CLSID,
                Flags: APO_FLAG_DEFAULT,
                szFriendlyName: wide("EliteMic"),
                szCopyrightInfo: wide("EliteMic contributors"),
                u32MajorVersion: 1,
                u32MinorVersion: 0,
                u32MinInputConnections: 1,
                u32MaxInputConnections: 1,
                u32MinOutputConnections: 1,
                u32MaxOutputConnections: 1,
                u32MaxInstances: u32::MAX,
                u32NumAPOInterfaces: 1,
                iidAPOInterfaceList: [IAudioProcessingObject::IID],
            });
        }
        Ok(props)
    }

    fn Initialize(&self, size: u32, data: *const u8) -> Result<()> {
        if data.is_null() || (size as usize) < size_of::<APOInitBaseStruct>() {
            log(format_args!("Initialize with {size} bytes rejected"));
            return Err(E_INVALIDARG.into());
        }
        let base = unsafe { ptr::read_unaligned(data as *const APOInitBaseStruct) };
        let mode = ((size as usize) >= size_of::<InitSystemEffects2>()).then(|| unsafe { ptr::read_unaligned(data as *const InitSystemEffects2) }.mode);
        let passthrough = mode.is_some_and(|m| m == MODE_COMMUNICATIONS || m == MODE_RAW);
        self.passthrough.store(passthrough, Relaxed);
        log(format_args!("Initialize {size} bytes, clsid {:?}, mode {mode:?}{}", base.clsid, if passthrough { ", communications: pass-through" } else { "" }));
        Ok(())
    }

    fn IsInputFormatSupported(&self, opposite: Ref<IAudioMediaType>, requested: Ref<IAudioMediaType>) -> Result<IAudioMediaType> {
        check_format(opposite, requested, "input")
    }

    fn IsOutputFormatSupported(&self, opposite: Ref<IAudioMediaType>, requested: Ref<IAudioMediaType>) -> Result<IAudioMediaType> {
        check_format(opposite, requested, "output")
    }

    fn GetInputChannelCount(&self) -> Result<u32> {
        match self.channels.load(Relaxed) {
            0 => Err(APOERR_NOT_INITIALIZED.into()),
            n => Ok(n),
        }
    }
}

impl IAudioProcessingObjectConfiguration_Impl for Apo_Impl {
    fn LockForProcess(&self, inputs: u32, input: *const *const APO_CONNECTION_DESCRIPTOR, outputs: u32, output: *const *const APO_CONNECTION_DESCRIPTOR) -> Result<()> {
        if inputs != 1 || outputs != 1 || input.is_null() || output.is_null() {
            return Err(APOERR_NUM_CONNECTIONS_INVALID.into());
        }
        let (input, output) = unsafe { (&**input, &**output) };
        let format = format_of(input.pFormat.as_ref().ok_or(E_POINTER)?)?;
        if format.dwSamplesPerFrame == 0 || format.dwBytesPerSampleContainer == 0 {
            log(format_args!("LockForProcess format rejected: {}", describe(&format)));
            return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.locked {
            return Err(APOERR_APO_LOCKED.into());
        }
        self.frame_bytes.store(format.dwSamplesPerFrame * format.dwBytesPerSampleContainer, Relaxed);
        if !usable(&format) {
            log(format_args!("LockForProcess {}: not processed, passed through", describe(&format)));
            self.channels.store(format.dwSamplesPerFrame, Relaxed);
            state.locked = true;
            return Ok(());
        }
        if state.calls.is_none() {
            state.calls = Calls::open().map_err(|e| log(format_args!("calls: {e}"))).ok();
        }
        if state.feed.is_none() && !self.passthrough.load(Relaxed) {
            state.feed = Link::open().map_err(|e| log(format_args!("link: {e}"))).ok().map(Feed::new);
        }
        let link = state.feed.as_ref().map(Feed::link);
        let (params, bypass) = link.map_or((Params::default(), false), |l: &Link| (l.params(), l.bypass()));
        let mut processor = Processor::new(params);
        processor.set_bypass(bypass);
        processor.reset();
        if let Some(speaker) = state.feed.as_ref().and_then(|f| f.remembered_speaker(REMEMBER_FOR)) {
            processor.remember_speaker(speaker);
        }
        let frames = input.u32MaxFrameCount.max(output.u32MaxFrameCount) as usize;
        let device = DeviceProcessor::new(processor, format.fFramesPerSecond.round() as u32, format.dwSamplesPerFrame as usize, frames);
        log(format_args!("LockForProcess {}, {frames} frames, link {}", describe(&format), if link.is_some() { "ok" } else { "missing" }));
        self.channels.store(format.dwSamplesPerFrame, Relaxed);
        state.running = Some(Running { device, bypass, in_call: false });
        state.locked = true;
        if let Some(feed) = &state.feed {
            feed.activated();
        }
        Ok(())
    }

    fn UnlockForProcess(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.locked {
            return Err(APOERR_ALREADY_UNLOCKED.into());
        }
        state.locked = false;
        state.running = None;
        self.channels.store(0, Relaxed);
        self.frame_bytes.store(0, Relaxed);
        log("UnlockForProcess");
        Ok(())
    }
}

impl IAudioProcessingObjectRT_Impl for Apo_Impl {
    fn APOProcess(&self, inputs: u32, input: *const *const APO_CONNECTION_PROPERTY, outputs: u32, output: *mut *mut APO_CONNECTION_PROPERTY) {
        if inputs < 1 || outputs < 1 || input.is_null() || output.is_null() {
            return;
        }
        let (input, output) = unsafe { (&**input, &mut **output) };
        let channels = self.channels.load(Relaxed) as usize;
        let frame_bytes = self.frame_bytes.load(Relaxed) as usize;
        let frames = input.u32ValidFrameCount as usize;
        let (src, dst) = (input.pBuffer as *const u8, output.pBuffer as *mut u8);
        if channels == 0 || frame_bytes == 0 || src.is_null() || dst.is_null() {
            return;
        }
        unsafe {
            if input.u32BufferFlags == BUFFER_SILENT {
                ptr::write_bytes(dst, 0, frames * frame_bytes);
            } else if !std::ptr::eq(src, dst) {
                ptr::copy_nonoverlapping(src, dst, frames * frame_bytes);
            }
        }
        output.u32ValidFrameCount = input.u32ValidFrameCount;
        output.u32BufferFlags = BUFFER_VALID;
        if self.broken.load(Relaxed) || self.passthrough.load(Relaxed) {
            return;
        }
        // Never contended in practice: the engine does not configure a stream while it runs.
        let Ok(mut state) = self.state.try_lock() else { return };
        // Only a float format gets a running filter (see LockForProcess).
        if state.running.is_none() {
            return;
        }
        let buffer = unsafe { std::slice::from_raw_parts_mut(dst as *mut f32, frames * channels) };
        if catch_unwind(AssertUnwindSafe(|| state.process(buffer))).is_err() {
            self.broken.store(true, Relaxed);
            log("panic in APOProcess, passing audio through from now on");
        }
    }

    fn CalcInputFrames(&self, frames: u32) -> u32 {
        frames
    }

    fn CalcOutputFrames(&self, frames: u32) -> u32 {
        frames
    }
}

impl IAudioSystemEffects_Impl for Apo_Impl {}

impl IAudioSystemEffects2_Impl for Apo_Impl {
    fn GetEffectsList(&self, ids: *mut *mut GUID, count: *mut u32, _event: HANDLE) -> Result<()> {
        if ids.is_null() || count.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *ids = ptr::null_mut();
            *count = 0;
        }
        Ok(())
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        if object.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *object = ptr::null_mut() };
        log(format_args!("CreateInstance {:?}{}", unsafe { *iid }, if outer.is_null() { "" } else { ", aggregated" }));
        let apo: IUnknown = Apo { state: Mutex::new(State::default()), channels: AtomicU32::new(0), frame_bytes: AtomicU32::new(0), broken: AtomicBool::new(false), passthrough: AtomicBool::new(false) }.into();
        // The audio engine aggregates its APOs; COM then only allows asking for IUnknown.
        if let Some(outer) = outer.as_ref() {
            if unsafe { *iid } != IUnknown::IID {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            unsafe { *object = crate::aggregate::wrap(apo, outer.as_raw())? };
            return Ok(());
        }
        let result = unsafe { apo.query(iid, object) };
        if result.is_err() {
            log(format_args!("CreateInstance: no interface {:?} ({result:?})", unsafe { *iid }));
        }
        result.ok()
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// # Safety
/// Called by COM with valid pointers.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, iid: *const GUID, object: *mut *mut c_void) -> HRESULT {
    if clsid.is_null() || iid.is_null() || object.is_null() {
        return E_POINTER;
    }
    unsafe { *object = ptr::null_mut() };
    if unsafe { *clsid } != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    log(format_args!("DllGetClassObject {:?}", unsafe { *iid }));
    let factory: IClassFactory = Factory.into();
    unsafe { factory.query(iid, object) }
}

/// Stays loaded: the audio engine keeps instances for as long as the endpoint exists.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
