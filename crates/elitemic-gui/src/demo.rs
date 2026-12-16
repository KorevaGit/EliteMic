//! Developer preview without a sound server: plays a WAV file through the real filter in real
//! time and feeds the window through the same shared-memory link the plugin uses.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use elitemic_dsp::{Params, Processor, FRAME, SAMPLE_RATE};
use elitemic_host::link::{Feed, Link};
use elitemic_host::mic::{MicState, Microphone, Status};

fn read_mono(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE {
        bail!("{} must be {SAMPLE_RATE} Hz", path.display());
    }
    let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => reader.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<Result<_, _>>()?,
    };
    Ok(samples.chunks(spec.channels as usize).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect())
}

pub fn spawn(wav: &Path, link: PathBuf) -> Result<()> {
    let samples = read_mono(wav)?;
    let mut feed = Feed::new(Link::open_at(&link)?);
    thread::spawn(move || {
        let mut processor = Processor::default();
        let mut bypass = false;
        feed.announce(&Params::default(), bypass);
        let mut out = [0.0; FRAME];
        let start = Instant::now();
        let mut frames = 0u32;
        loop {
            for chunk in samples.as_chunks::<FRAME>().0 {
                let commands = feed.poll();
                if let Some(params) = commands.params {
                    processor.set_params(params);
                }
                if let Some(b) = commands.bypass {
                    bypass = b;
                    processor.set_bypass(b);
                }
                if commands.reset {
                    processor.forget_speaker();
                }
                processor.process_with(chunk, &mut out, |info| feed.publish(info, bypass));
                frames += 1;
                if let Some(wait) = (start + Duration::from_millis(10) * frames).checked_duration_since(Instant::now()) {
                    thread::sleep(wait);
                }
            }
        }
    });
    Ok(())
}

#[cfg(unix)]
pub fn status() -> Status {
    let headset = Microphone { name: "alsa_input.usb-Logitech_USB_Headset-00.mono-fallback".into(), description: "Logitech USB Headset Mono".into() };
    Status {
        server: elitemic_host::pactl::Server {
            name: "PulseAudio (on PipeWire 1.0.5)".into(),
            version: "15.0.0".into(),
            default_source: elitemic_host::mic::SOURCE.into(),
        },
        state: MicState::On,
        modules: Vec::new(),
        master: Some(headset.name.clone()),
        microphones: vec![
            headset,
            Microphone { name: "alsa_input.pci-0000_00_1f.3.analog-stereo".into(), description: "Встроенное аудио Аналоговый стерео".into() },
        ],
    }
}

#[cfg(windows)]
pub fn status() -> Status {
    let headset = Microphone { name: "{0.0.1.00000000}.{6f1c0c1e-0000-0000-0000-000000000001}".into(), description: "Микрофон (Logitech USB Headset)".into() };
    Status {
        state: MicState::On,
        master: Some(headset.name.clone()),
        default_source: Some(headset.name.clone()),
        dll: None,
        installs: Vec::new(),
        not_loaded: Vec::new(),
        microphones: vec![
            headset,
            Microphone { name: "{0.0.1.00000000}.{6f1c0c1e-0000-0000-0000-000000000002}".into(), description: "Микрофон (Realtek High Definition Audio)".into() },
        ],
    }
}
