use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use elitemic_dsp::{Engine, Params, FRAME, FRAME_MS, SAMPLE_RATE};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

fn read_mono(path: &Path) -> Result<Vec<f32>> {
    let mut reader = WavReader::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE {
        bail!("{} is {} Hz; only {SAMPLE_RATE} Hz is supported", path.display(), spec.sample_rate);
    }
    let samples: Vec<f32> = match spec.sample_format {
        SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<Result<_, _>>()?
        }
    };
    let channels = spec.channels as usize;
    Ok(samples.chunks(channels).map(|frame| frame.iter().sum::<f32>() / channels as f32).collect())
}

pub fn process(input: &Path, output: &Path, trace: Option<&Path>, params: Params) -> Result<()> {
    let mut samples = read_mono(input)?;
    samples.resize(samples.len().div_ceil(FRAME) * FRAME, 0.0);
    let spec = WavSpec { channels: 1, sample_rate: SAMPLE_RATE, bits_per_sample: 16, sample_format: SampleFormat::Int };
    let mut writer = WavWriter::create(output, spec).with_context(|| format!("cannot create {}", output.display()))?;
    let mut trace = trace.map(File::create).transpose()?.map(BufWriter::new);
    if let Some(trace) = trace.as_mut() {
        writeln!(trace, "time_s,vad,level_db,speaker_db,open")?;
    }
    let mut engine = Engine::new(params);
    let mut frame = [0.0; FRAME];
    let mut open_frames = 0;
    for (index, chunk) in samples.chunks(FRAME).enumerate() {
        let info = engine.process_frame(chunk, &mut frame);
        open_frames += info.open as usize;
        for sample in frame {
            writer.write_sample((sample * i16::MAX as f32) as i16)?;
        }
        if let Some(trace) = trace.as_mut() {
            let speaker = info.speaker_db.map(|s| format!("{s:.1}")).unwrap_or_default();
            writeln!(trace, "{:.2},{:.3},{:.1},{speaker},{}", index as f32 * FRAME_MS / 1000.0, info.vad, info.level_db, info.open as u8)?;
        }
    }
    writer.finalize()?;
    let frames = samples.len() / FRAME;
    println!("{}: {:.1} s, gate open {:.0}% of the time", output.display(), frames as f32 * FRAME_MS / 1000.0, 100.0 * open_frames as f32 / frames.max(1) as f32);
    Ok(())
}
