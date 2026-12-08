//! COM aggregation for the APO. The audio engine creates every APO aggregated (it passes an
//! outer IUnknown to `CreateInstance`, as Equalizer APO's `INonDelegatingUnknown` expects);
//! `#[implement]` objects cannot be aggregated, so this wraps one: a non-delegating inner
//! IUnknown owned by the outer object, and per-interface tear-offs whose IUnknown methods go
//! to the outer object and whose other methods forward to the wrapped object.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::{IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT};
use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, HANDLE, S_OK};
use windows::Win32::Media::Audio::Apo::*;

#[repr(C)]
struct Tear {
    vtbl: *const c_void,
    owner: *const Aggregate,
    real: *mut c_void,
}

#[repr(C)]
struct Aggregate {
    /// Non-delegating IUnknown: what the outer object holds and queries.
    inner: *const IUnknown_Vtbl,
    refs: AtomicU32,
    /// Not AddRef'd: the outer object owns us (COM aggregation rule).
    outer: *mut c_void,
    apo: Tear,
    rt: Tear,
    config: Tear,
    effects: Tear,
    _object: (IAudioProcessingObject, IAudioProcessingObjectRT, IAudioProcessingObjectConfiguration, IAudioSystemEffects2),
}

/// Wraps `object` (implementing all four interfaces) for aggregation in `outer`; returns the
/// inner IUnknown with one reference.
pub fn wrap(object: IUnknown, outer: *mut c_void) -> windows::core::Result<*mut c_void> {
    let interfaces = (object.cast::<IAudioProcessingObject>()?, object.cast::<IAudioProcessingObjectRT>()?, object.cast::<IAudioProcessingObjectConfiguration>()?, object.cast::<IAudioSystemEffects2>()?);
    let tear = |vtbl: *const c_void, real: *mut c_void| Tear { vtbl, owner: std::ptr::null(), real };
    let mut boxed = Box::new(Aggregate {
        inner: &INNER,
        refs: AtomicU32::new(1),
        outer,
        apo: tear(&APO as *const _ as _, interfaces.0.as_raw()),
        rt: tear(&RT as *const _ as _, interfaces.1.as_raw()),
        config: tear(&CONFIG as *const _ as _, interfaces.2.as_raw()),
        effects: tear(&EFFECTS as *const _ as _, interfaces.3.as_raw()),
        _object: interfaces,
    });
    let owner: *const Aggregate = &*boxed;
    for t in [&mut boxed.apo, &mut boxed.rt, &mut boxed.config, &mut boxed.effects] {
        t.owner = owner;
    }
    Ok(Box::into_raw(boxed) as *mut c_void)
}

unsafe fn outer_vtbl(outer: *mut c_void) -> &'static IUnknown_Vtbl {
    unsafe { &**(outer as *const *const IUnknown_Vtbl) }
}

// Non-delegating IUnknown.
unsafe extern "system" fn inner_query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let agg = unsafe { &*(this as *const Aggregate) };
    let iid = unsafe { *iid };
    let found: *const Tear = if iid == IUnknown::IID {
        unsafe { *out = this };
        agg.refs.fetch_add(1, Ordering::Relaxed);
        return S_OK;
    } else if iid == IAudioProcessingObject::IID {
        &agg.apo
    } else if iid == IAudioProcessingObjectRT::IID {
        &agg.rt
    } else if iid == IAudioProcessingObjectConfiguration::IID {
        &agg.config
    } else if iid == IAudioSystemEffects::IID || iid == IAudioSystemEffects2::IID {
        &agg.effects
    } else {
        unsafe { *out = std::ptr::null_mut() };
        return E_NOINTERFACE;
    };
    unsafe {
        (outer_vtbl(agg.outer).AddRef)(agg.outer);
        *out = found as *mut c_void;
    }
    S_OK
}

unsafe extern "system" fn inner_add_ref(this: *mut c_void) -> u32 {
    unsafe { &*(this as *const Aggregate) }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn inner_release(this: *mut c_void) -> u32 {
    let left = unsafe { &*(this as *const Aggregate) }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        drop(unsafe { Box::from_raw(this as *mut Aggregate) });
    }
    left
}

static INNER: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: inner_query, AddRef: inner_add_ref, Release: inner_release };

// Tear-off IUnknown: always the outer object's.
unsafe fn tear(this: *mut c_void) -> &'static Tear {
    unsafe { &*(this as *const Tear) }
}

unsafe fn outer_of(this: *mut c_void) -> *mut c_void {
    unsafe { (*tear(this).owner).outer }
}

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    unsafe {
        let outer = outer_of(this);
        (outer_vtbl(outer).QueryInterface)(outer, iid, out)
    }
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    unsafe {
        let outer = outer_of(this);
        (outer_vtbl(outer).AddRef)(outer)
    }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    unsafe {
        let outer = outer_of(this);
        (outer_vtbl(outer).Release)(outer)
    }
}

const UNKNOWN: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: query, AddRef: add_ref, Release: release };

/// The wrapped object's vtable of type `V` and its interface pointer.
unsafe fn real<V>(this: *mut c_void) -> (&'static V, *mut c_void) {
    unsafe {
        let real = tear(this).real;
        (&**(real as *const *const V), real)
    }
}

macro_rules! forward {
    ($vtbl:ty, $name:ident, $method:ident, ($($arg:ident: $ty:ty),*) -> $ret:ty) => {
        unsafe extern "system" fn $name(this: *mut c_void $(, $arg: $ty)*) -> $ret {
            unsafe {
                let (v, real) = real::<$vtbl>(this);
                (v.$method)(real $(, $arg)*)
            }
        }
    };
}

type P = *mut c_void;
forward!(IAudioProcessingObject_Vtbl, reset, Reset, () -> HRESULT);
forward!(IAudioProcessingObject_Vtbl, get_latency, GetLatency, (t: *mut i64) -> HRESULT);
forward!(IAudioProcessingObject_Vtbl, get_registration, GetRegistrationProperties, (p: *mut *mut APO_REG_PROPERTIES) -> HRESULT);
forward!(IAudioProcessingObject_Vtbl, initialize, Initialize, (n: u32, d: *const u8) -> HRESULT);
forward!(IAudioProcessingObject_Vtbl, input_supported, IsInputFormatSupported, (a: P, b: P, c: *mut P) -> HRESULT);
forward!(IAudioProcessingObject_Vtbl, output_supported, IsOutputFormatSupported, (a: P, b: P, c: *mut P) -> HRESULT);
forward!(IAudioProcessingObject_Vtbl, input_channels, GetInputChannelCount, (n: *mut u32) -> HRESULT);
forward!(IAudioProcessingObjectRT_Vtbl, process, APOProcess, (a: u32, b: *const *const APO_CONNECTION_PROPERTY, c: u32, d: *mut *mut APO_CONNECTION_PROPERTY) -> ());
forward!(IAudioProcessingObjectRT_Vtbl, calc_input, CalcInputFrames, (n: u32) -> u32);
forward!(IAudioProcessingObjectRT_Vtbl, calc_output, CalcOutputFrames, (n: u32) -> u32);
forward!(IAudioProcessingObjectConfiguration_Vtbl, lock, LockForProcess, (a: u32, b: *const *const APO_CONNECTION_DESCRIPTOR, c: u32, d: *const *const APO_CONNECTION_DESCRIPTOR) -> HRESULT);
forward!(IAudioProcessingObjectConfiguration_Vtbl, unlock, UnlockForProcess, () -> HRESULT);
forward!(IAudioSystemEffects2_Vtbl, effects_list, GetEffectsList, (a: *mut *mut GUID, b: *mut u32, c: HANDLE) -> HRESULT);

static APO: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: UNKNOWN,
    Reset: reset,
    GetLatency: get_latency,
    GetRegistrationProperties: get_registration,
    Initialize: initialize,
    IsInputFormatSupported: input_supported,
    IsOutputFormatSupported: output_supported,
    GetInputChannelCount: input_channels,
};
static RT: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl { base__: UNKNOWN, APOProcess: process, CalcInputFrames: calc_input, CalcOutputFrames: calc_output };
static CONFIG: IAudioProcessingObjectConfiguration_Vtbl = IAudioProcessingObjectConfiguration_Vtbl { base__: UNKNOWN, LockForProcess: lock, UnlockForProcess: unlock };
static EFFECTS: IAudioSystemEffects2_Vtbl = IAudioSystemEffects2_Vtbl { base__: IAudioSystemEffects_Vtbl { base__: UNKNOWN }, GetEffectsList: effects_list };
