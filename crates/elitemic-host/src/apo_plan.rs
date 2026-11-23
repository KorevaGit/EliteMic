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
pub const SFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},5";
/// PKEY_AudioEndpoint_Disable_SysFx: "Audio enhancements" switched off for the device.
pub const DISABLE_ENHANCEMENTS: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";
pub const DEFAULT_MODE: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";

pub const SLOTS: [&str; 5] = [LFX, GFX, SFX, MFX, EFX];
/// Everything `install_ops` may touch; backed up before and restored on removal.
pub const TOUCHED: [&str; 7] = [LFX, GFX, SFX, MFX, EFX, SFX_MODES, DISABLE_ENHANCEMENTS];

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
    SetMultiString(&'static str, String),
    Delete(&'static str),
}

pub fn install_ops(mode: Mode, exists: impl Fn(&str) -> bool) -> Vec<Op> {
    let ours = || APO_CLSID.to_string();
    let mut ops = match mode {
        Mode::Lfx => vec![Op::SetString(LFX, ours()), Op::Delete(SFX), Op::Delete(MFX), Op::Delete(EFX)],
        Mode::Sfx => {
            let mut ops = vec![Op::Delete(LFX), Op::Delete(GFX), Op::SetString(SFX, ours())];
            if !exists(SFX_MODES) {
                ops.push(Op::SetMultiString(SFX_MODES, DEFAULT_MODE.into()));
            }
            ops
        }
    };
    ops.push(Op::Delete(DISABLE_ENHANCEMENTS));
    ops.retain(|op| !matches!(op, Op::Delete(name) if !exists(name)));
    ops
}

pub fn is_ours(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case(APO_CLSID)
}

/// The slot that holds the EliteMic APO, given a lookup of the endpoint's string values.
pub fn installed_slot(value: impl Fn(&str) -> Option<String>) -> Option<&'static str> {
    SLOTS.into_iter().find(|slot| value(slot).is_some_and(|v| is_ours(&v)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lfx_install_clears_newer_slots_that_exist() {
        let present = [SFX, MFX, GFX, DISABLE_ENHANCEMENTS];
        let ops = install_ops(Mode::Lfx, |n| present.contains(&n));
        assert_eq!(ops, vec![Op::SetString(LFX, APO_CLSID.into()), Op::Delete(SFX), Op::Delete(MFX), Op::Delete(DISABLE_ENHANCEMENTS)]);
    }

    #[test]
    fn sfx_install_adds_processing_mode_only_when_missing() {
        let ops = install_ops(Mode::Sfx, |_| false);
        assert_eq!(ops, vec![Op::SetString(SFX, APO_CLSID.into()), Op::SetMultiString(SFX_MODES, DEFAULT_MODE.into())]);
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
    fn finds_our_slot_case_insensitively() {
        let lower = APO_CLSID.to_lowercase();
        assert_eq!(installed_slot(|n| (n == SFX).then(|| lower.clone())), Some(SFX));
        assert_eq!(installed_slot(|n| (n == LFX).then(|| "{62dc1a93-ae24-464c-a43e-452f824c4250}".into())), None);
    }
}
