//! Which FxProperties values the Windows installer writes on a capture endpoint, kept free of
//! Windows calls so it can be tested anywhere. Mirrors Equalizer APO's choices for inputs: by
//! default the legacy pre-mix slot (LFX), which Windows 10/11 still honour, with the newer
//! stream/mode/endpoint slots cleared so the endpoint does not mix both registration styles.

/// CLSID of the EliteMic APO (`elitemic_apo.dll`).
pub const APO_CLSID: &str = "{2734462C-EBCF-4273-98ED-D9CF13A0A02D}";

pub const LFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},1";
pub const GFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},2";
pub const SFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5";
pub const MFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6";
pub const EFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";
/// Composite slots (REG_MULTI_SZ, several CLSIDs); drivers with Waves or Dolby often use them,
/// and Windows prefers them to the single-CLSID slots.
pub const SFX_COMPOSITE: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13";
pub const MFX_COMPOSITE: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14";
pub const EFX_COMPOSITE: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15";
pub const SFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},5";
pub const EFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},7";
/// PKEY_AudioEndpoint_Disable_SysFx: "Audio enhancements" switched off for the device.
pub const DISABLE_ENHANCEMENTS: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";
pub const DEFAULT_MODE: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";

pub const SLOTS: [&str; 5] = [LFX, GFX, SFX, MFX, EFX];
/// Everything `install_ops` may touch; backed up before and restored on removal.
pub const TOUCHED: [&str; 11] = [LFX, GFX, SFX, MFX, EFX, SFX_COMPOSITE, MFX_COMPOSITE, EFX_COMPOSITE, SFX_MODES, EFX_MODES, DISABLE_ENHANCEMENTS];
/// Slots that may hold several CLSIDs (REG_MULTI_SZ).
pub const COMPOSITES: [&str; 3] = [SFX_COMPOSITE, MFX_COMPOSITE, EFX_COMPOSITE];
/// Windows' own effect DLLs (in System32): EliteMic may take their place, they come back on removal.
const MICROSOFT_DLLS: [&str; 2] = ["wmalfxgfxdsp.dll", "msapofxproxy.dll"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Legacy pre-mix effect (LFX). Default, like Equalizer APO.
    Lfx,
    /// Stream effect (SFX) with the default processing mode.
    Sfx,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s.to_ascii_lowercase().as_str() {
            "lfx" => Some(Mode::Lfx),
            "sfx" => Some(Mode::Sfx),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    SetString(&'static str, String),
    SetMultiString(&'static str, Vec<String>),
    Delete(&'static str),
}

pub fn install_ops(mode: Mode, exists: impl Fn(&str) -> bool) -> Vec<Op> {
    let ours = || APO_CLSID.to_string();
    let mut ops = match mode {
        Mode::Lfx => vec![
            Op::SetString(LFX, ours()),
            Op::Delete(SFX),
            Op::Delete(MFX),
            Op::Delete(EFX),
            Op::Delete(SFX_COMPOSITE),
            Op::Delete(MFX_COMPOSITE),
            Op::Delete(EFX_COMPOSITE),
        ],
        Mode::Sfx => {
            let mut ops = vec![Op::Delete(LFX), Op::Delete(GFX), Op::SetString(SFX, ours()), Op::Delete(SFX_COMPOSITE)];
            if !exists(SFX_MODES) {
                ops.push(Op::SetMultiString(SFX_MODES, vec![DEFAULT_MODE.into()]));
            }
            ops
        }
    };
    ops.push(Op::Delete(DISABLE_ENHANCEMENTS));
    ops.retain(|op| !matches!(op, Op::Delete(name) if !exists(name)));
    ops
}

/// An effect another vendor put on the microphone (Waves MaxxAudio, Realtek, Dolby...) that
/// installing would remove. EliteMic refuses then: those effects run in the same audiodg.exe as
/// EliteSIP's calls, and taking them off (or switching "enhancements" back on) changes the sound
/// of every application on that microphone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Foreign {
    pub slot: &'static str,
    pub clsid: String,
    pub dll: Option<String>,
}

pub fn is_microsoft_dll(path: &str) -> bool {
    let path = path.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase();
    let file = path.rsplit('\\').next().unwrap_or_default();
    in_system32(&path) && MICROSOFT_DLLS.contains(&file)
}

/// A DLL in System32 (or named without a folder, which resolves there). Vendor effects live
/// there too, so this alone does not make an effect Windows' own.
pub fn in_system32(path: &str) -> bool {
    let path = path.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase();
    let dir = path.rsplit_once('\\').map_or("", |(dir, _)| dir);
    dir.is_empty() || dir == r"%systemroot%\system32" || dir == r"%windir%\system32" || dir.ends_with(r":\windows\system32")
}

/// Whether another mode is worth trying on an endpoint whose filter Windows did not load:
/// only a plain install in the first mode's slot has one (a chained install has no choice).
pub fn alternative(first: Mode, slot: &str) -> Option<Mode> {
    match (first, slot) {
        (Mode::Lfx, LFX) => Some(Mode::Sfx),
        (Mode::Sfx, SFX) => Some(Mode::Lfx),
        _ => None,
    }
}

/// The filter sits in the slot of the mode tried second.
pub fn is_fallback(first: Mode, slot: &str) -> bool {
    matches!((first, slot), (Mode::Lfx, SFX) | (Mode::Sfx, LFX))
}

/// Foreign effects in the slots `ops` would overwrite or delete. `values` lists the CLSIDs in
/// a value (several for composite slots), `dll_of` gives a CLSID's InprocServer32.
pub fn foreign_effects(ops: &[Op], values: impl Fn(&str) -> Vec<String>, dll_of: impl Fn(&str) -> Option<String>) -> Vec<Foreign> {
    let effect_slots = [LFX, GFX, SFX, MFX, EFX, SFX_COMPOSITE, MFX_COMPOSITE, EFX_COMPOSITE];
    let slots = ops.iter().filter_map(|op| match op {
        Op::SetString(name, _) | Op::Delete(name) => effect_slots.into_iter().find(|s| s == name),
        Op::SetMultiString(..) => None,
    });
    let mut found = Vec::new();
    for slot in slots {
        for clsid in values(slot).into_iter().map(|v| v.trim().to_string()).filter(|v| !v.is_empty() && !is_ours(v)) {
            let dll = dll_of(&clsid);
            if !dll.as_deref().is_some_and(is_microsoft_dll) {
                found.push(Foreign { slot, clsid, dll });
            }
        }
    }
    found
}

pub fn is_ours(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case(APO_CLSID)
}

/// The slot that holds the EliteMic APO, given the CLSIDs in each of the endpoint's values.
pub fn installed_slot(values: impl Fn(&str) -> Vec<String>) -> Option<&'static str> {
    SLOTS.into_iter().chain(COMPOSITES).find(|slot| values(slot).iter().any(|v| is_ours(v)))
}

/// Ops that add EliteMic after the driver's own effects instead of replacing them (used when
/// `install_ops` would remove a vendor effect). Modern drivers (SFX/MFX/EFX): EliteMic goes last
/// in the endpoint composite list, the driver's single EFX moves into that list. Legacy drivers
/// (LFX/GFX): EliteMic takes the free one of the two. `None` when there is no room.
pub fn chain_ops(values: impl Fn(&str) -> Vec<String>) -> Option<Vec<Op>> {
    let has = |name: &str| !values(name).is_empty();
    let modern = [SFX, MFX, EFX].into_iter().chain(COMPOSITES).any(has);
    let mut ops = if modern {
        let mut list = if has(EFX_COMPOSITE) { values(EFX_COMPOSITE) } else { values(EFX) };
        list.retain(|v| !is_ours(v));
        list.push(APO_CLSID.into());
        let mut ops = vec![Op::SetMultiString(EFX_COMPOSITE, list)];
        if has(EFX) {
            ops.push(Op::Delete(EFX));
        }
        if !has(EFX_MODES) {
            ops.push(Op::SetMultiString(EFX_MODES, vec![DEFAULT_MODE.into()]));
        }
        ops
    } else if !has(GFX) {
        vec![Op::SetString(GFX, APO_CLSID.into())]
    } else if !has(LFX) {
        vec![Op::SetString(LFX, APO_CLSID.into())]
    } else {
        return None;
    };
    if has(DISABLE_ENHANCEMENTS) {
        ops.push(Op::Delete(DISABLE_ENHANCEMENTS));
    }
    Some(ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lfx_install_clears_newer_slots_that_exist() {
        let present = [SFX, MFX, GFX, MFX_COMPOSITE, DISABLE_ENHANCEMENTS];
        let ops = install_ops(Mode::Lfx, |n| present.contains(&n));
        assert_eq!(
            ops,
            vec![Op::SetString(LFX, APO_CLSID.into()), Op::Delete(SFX), Op::Delete(MFX), Op::Delete(MFX_COMPOSITE), Op::Delete(DISABLE_ENHANCEMENTS)]
        );
    }

    #[test]
    fn sfx_install_adds_processing_mode_only_when_missing() {
        let ops = install_ops(Mode::Sfx, |_| false);
        assert_eq!(ops, vec![Op::SetString(SFX, APO_CLSID.into()), Op::SetMultiString(SFX_MODES, vec![DEFAULT_MODE.into()])]);
        let ops = install_ops(Mode::Sfx, |n| n == SFX_MODES || n == LFX);
        assert_eq!(ops, vec![Op::Delete(LFX), Op::SetString(SFX, APO_CLSID.into())]);
    }

    #[test]
    fn every_touched_value_is_backed_up() {
        for mode in [Mode::Lfx, Mode::Sfx] {
            for op in install_ops(mode, |_| true).into_iter().chain(install_ops(mode, |_| false)) {
                let (Op::SetString(n, _) | Op::SetMultiString(n, _) | Op::Delete(n)) = op;
                assert!(TOUCHED.contains(&n), "{n}");
            }
        }
    }

    #[test]
    fn second_mode_only_for_a_plain_install() {
        assert_eq!(alternative(Mode::Lfx, LFX), Some(Mode::Sfx));
        assert_eq!(alternative(Mode::Sfx, SFX), Some(Mode::Lfx));
        assert_eq!(alternative(Mode::Lfx, SFX), None);
        assert_eq!(alternative(Mode::Lfx, GFX), None);
        assert_eq!(alternative(Mode::Lfx, EFX_COMPOSITE), None);
        assert!(is_fallback(Mode::Lfx, SFX) && is_fallback(Mode::Sfx, LFX));
        assert!(!is_fallback(Mode::Lfx, LFX) && !is_fallback(Mode::Lfx, GFX));
    }

    #[test]
    fn finds_our_slot_case_insensitively() {
        let lower = APO_CLSID.to_lowercase();
        assert_eq!(installed_slot(|n| if n == SFX { vec![lower.clone()] } else { Vec::new() }), Some(SFX));
        assert_eq!(installed_slot(|n| if n == LFX { vec!["{62dc1a93-ae24-464c-a43e-452f824c4250}".into()] } else { Vec::new() }), None);
    }

    const WAVES: &str = "{AD31A5A4-8B4A-4ED6-9E07-5A4BC8D0F0A2}";
    const WINDOWS_FX: &str = "{62dc1a93-ae24-464c-a43e-452f824c4250}";

    fn dll(clsid: &str) -> Option<String> {
        match clsid {
            WAVES => Some(r"C:\Windows\System32\DriverStore\FileRepository\maxx.inf_amd64\MaxxAudioAPO64.dll".into()),
            WINDOWS_FX => Some(r"%SystemRoot%\System32\WMALFXGFXDSP.dll".into()),
            _ => None,
        }
    }

    #[test]
    fn vendor_effects_block_the_install_windows_ones_do_not() {
        let ops = install_ops(Mode::Lfx, |_| true);
        let windows_only = |n: &str| if n == LFX { vec![WINDOWS_FX.to_string()] } else { Vec::new() };
        assert!(foreign_effects(&ops, windows_only, dll).is_empty());
        let waves = |n: &str| if n == MFX_COMPOSITE { vec![WINDOWS_FX.to_string(), WAVES.to_string()] } else { Vec::new() };
        let found = foreign_effects(&ops, waves, dll);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].slot, found[0].clsid.as_str()), (MFX_COMPOSITE, WAVES));
    }

    #[test]
    fn unknown_or_ours_effects() {
        let ops = install_ops(Mode::Lfx, |_| true);
        assert_eq!(foreign_effects(&ops, |n| if n == SFX { vec!["{0000}".into()] } else { Vec::new() }, dll).len(), 1);
        assert!(foreign_effects(&ops, |n| if n == LFX { vec![APO_CLSID.to_lowercase()] } else { Vec::new() }, dll).is_empty());
        // GFX stays untouched in LFX mode, so a vendor effect there does not matter.
        assert!(foreign_effects(&ops, |n| if n == GFX { vec![WAVES.into()] } else { Vec::new() }, dll).is_empty());
    }

    const REALTEK: &str = "{5860E1C5-F95C-4A7A-8EC8-8AEF24F379A1}";

    fn lookup(values: &'static [(&'static str, &'static [&'static str])]) -> impl Fn(&str) -> Vec<String> {
        move |n| values.iter().find(|(k, _)| *k == n).map(|(_, v)| v.iter().map(|s| s.to_string()).collect()).unwrap_or_default()
    }

    #[test]
    fn chain_puts_us_last_in_the_endpoint_list() {
        let ops = chain_ops(lookup(&[(SFX, &[REALTEK]), (EFX, &[REALTEK]), (EFX_MODES, &[DEFAULT_MODE])])).unwrap();
        assert_eq!(ops, vec![Op::SetMultiString(EFX_COMPOSITE, vec![REALTEK.into(), APO_CLSID.into()]), Op::Delete(EFX)]);
        let ops = chain_ops(lookup(&[(EFX_COMPOSITE, &[REALTEK, "{2734462c-ebcf-4273-98ed-d9cf13a0a02d}"])])).unwrap();
        assert_eq!(ops[0], Op::SetMultiString(EFX_COMPOSITE, vec![REALTEK.into(), APO_CLSID.into()]));
        assert_eq!(ops[1], Op::SetMultiString(EFX_MODES, vec![DEFAULT_MODE.into()]));
        assert_eq!(installed_slot(lookup(&[(EFX_COMPOSITE, &[REALTEK, APO_CLSID])])), Some(EFX_COMPOSITE));
    }

    #[test]
    fn chain_on_legacy_drivers_takes_the_free_slot() {
        assert_eq!(chain_ops(lookup(&[(LFX, &[REALTEK])])), Some(vec![Op::SetString(GFX, APO_CLSID.into())]));
        assert_eq!(chain_ops(lookup(&[(LFX, &[REALTEK]), (GFX, &[REALTEK])])), None);
    }

    #[test]
    fn chain_touches_only_backed_up_values() {
        for ops in [chain_ops(lookup(&[(EFX, &[REALTEK])])), chain_ops(lookup(&[(LFX, &[REALTEK]), (DISABLE_ENHANCEMENTS, &["1"])]))] {
            for op in ops.unwrap() {
                let (Op::SetString(n, _) | Op::SetMultiString(n, _) | Op::Delete(n)) = op;
                assert!(TOUCHED.contains(&n), "{n}");
            }
        }
    }

    #[test]
    fn microsoft_dlls_only_from_system32() {
        assert!(is_microsoft_dll(r"%SystemRoot%\System32\WMALFXGFXDSP.dll"));
        assert!(is_microsoft_dll(r"C:\Windows\system32\MsApoFxProxy.dll"));
        assert!(!is_microsoft_dll(r"C:\Windows\System32\DriverStore\FileRepository\x\WMALFXGFXDSP.dll"));
        assert!(!is_microsoft_dll(r"C:\Windows\System32\MaxxAudioAPO64.dll"));
    }
}
