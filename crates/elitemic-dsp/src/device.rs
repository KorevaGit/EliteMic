//! Adapter for hosts that hand the filter whatever format the device runs at (Windows APOs):
//! interleaved float frames at any rate and channel count. The filter itself runs on the mono
//! mix at 48 kHz; the result goes to every channel. Nothing allocates after construction
//! unless a host suddenly passes a larger block than announced.

use std::collections::VecDeque;

use crate::{FrameInfo, Processor, SAMPLE_RATE};

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn lowpass(cutoff: f64, rate: f64) -> Self {
        let (sin, cos) = (2.0 * std::f64::consts::PI * cutoff / rate).sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos) / 2.0 / a0) as f32,
            b1: ((1.0 - cos) / a0) as f32,
            b2: ((1.0 - cos) / 2.0 / a0) as f32,
            a1: (-2.0 * cos / a0) as f32,
            a2: ((1.0 - alpha) / a0) as f32,
            ..Self::default()
        }
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

fn cubic(h: &[f32; 4], t: f32) -> f32 {
    let [p0, p1, p2, p3] = *h;
    p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)))
}

/// Streaming Catmull-Rom resampler with a 4th-order low-pass on the high-rate side, enough for
/// speech between the usual device rates (16, 44.1, 48 kHz...).
pub struct Resampler {
    step: f64,
    pos: f64,
    hist: [f32; 4],
    pre: Option<[Biquad; 2]>,
    post: Option<[Biquad; 2]>,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let cutoff = 0.45 * from.min(to) as f64;
        Self {
            step: from as f64 / to as f64,
            pos: 0.0,
            hist: [0.0; 4],
            pre: (from > to).then(|| [Biquad::lowpass(cutoff, from as f64); 2]),
            post: (to > from).then(|| [Biquad::lowpass(cutoff, to as f64); 2]),
        }
    }

    /// Upper bound of the samples produced for `n` input samples.
    pub fn max_output(&self, n: usize) -> usize {
        (n as f64 / self.step).ceil() as usize + 2
    }

    /// Returns how many samples were written to `out` (never more than `out.len()`).
    pub fn process(&mut self, input: &[f32], out: &mut [f32]) -> usize {
        let mut n = 0;
        for &x in input {
            let x = self.pre.as_mut().map_or(x, |f| f.iter_mut().fold(x, |v, b| b.run(v)));
            self.hist = [self.hist[1], self.hist[2], self.hist[3], x];
            while self.pos < 1.0 {
                let y = cubic(&self.hist, self.pos as f32);
                let y = self.post.as_mut().map_or(y, |f| f.iter_mut().fold(y, |v, b| b.run(v)));
                if n < out.len() {
                    out[n] = y;
                    n += 1;
                }
                self.pos += self.step;
            }
            self.pos -= 1.0;
        }
        n
    }
}

/// Device-rate samples kept in hand so the resampled output always covers the block.
const PREFILL: usize = 8;

struct Convert {
    up: Resampler,
    down: Resampler,
    high_in: Vec<f32>,
    high_out: Vec<f32>,
    low: Vec<f32>,
    fifo: VecDeque<f32>,
}

pub struct DeviceProcessor {
    pub processor: Processor,
    rate: u32,
    channels: usize,
    max_frames: usize,
    mono: Vec<f32>,
    out: Vec<f32>,
    convert: Option<Convert>,
}

impl DeviceProcessor {
    pub fn new(processor: Processor, rate: u32, channels: usize, max_frames: usize) -> Self {
        let mut device = Self { processor, rate, channels: channels.max(1), max_frames: 0, mono: Vec::new(), out: Vec::new(), convert: None };
        device.convert = (rate != SAMPLE_RATE).then(|| Convert {
            up: Resampler::new(rate, SAMPLE_RATE),
            down: Resampler::new(SAMPLE_RATE, rate),
            high_in: Vec::new(),
            high_out: Vec::new(),
            low: Vec::new(),
            fifo: VecDeque::new(),
        });
        device.reserve(max_frames.max(1));
        if let Some(c) = device.convert.as_mut() {
            c.fifo.extend([0.0; PREFILL]);
        }
        device
    }

    fn reserve(&mut self, frames: usize) {
        if frames <= self.max_frames {
            return;
        }
        self.max_frames = frames;
        self.mono.resize(frames, 0.0);
        self.out.resize(frames, 0.0);
        if let Some(c) = self.convert.as_mut() {
            let high = c.up.max_output(frames);
            c.high_in.resize(high, 0.0);
            c.high_out.resize(high, 0.0);
            c.low.resize(c.down.max_output(high), 0.0);
            let wanted = 2 * frames + 4 * PREFILL;
            c.fifo.reserve(wanted.saturating_sub(c.fifo.len()));
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Delay from input to output, in device frames.
    pub fn latency_frames(&self) -> usize {
        let filter = (Processor::LATENCY as u64 * self.rate as u64).div_ceil(SAMPLE_RATE as u64) as usize;
        filter + if self.convert.is_some() { PREFILL + 4 } else { 0 }
    }

    /// Filters interleaved frames in place, calling `on_frame` for every 10 ms filter frame.
    pub fn process(&mut self, buffer: &mut [f32], on_frame: impl FnMut(&FrameInfo)) {
        let channels = self.channels;
        let frames = buffer.len() / channels;
        self.reserve(frames);
        for (mono, frame) in self.mono.iter_mut().zip(buffer.chunks_exact(channels)) {
            *mono = frame.iter().sum::<f32>() / channels as f32;
        }
        match self.convert.as_mut() {
            None => self.processor.process_with(&self.mono[..frames], &mut self.out[..frames], on_frame),
            Some(c) => {
                let high = c.up.process(&self.mono[..frames], &mut c.high_in);
                self.processor.process_with(&c.high_in[..high], &mut c.high_out[..high], on_frame);
                let low = c.down.process(&c.high_out[..high], &mut c.low);
                let room = c.fifo.capacity() - c.fifo.len();
                if low > room {
                    c.fifo.drain(..(low - room).min(c.fifo.len()));
                }
                c.fifo.extend(&c.low[..low]);
                for out in &mut self.out[..frames] {
                    *out = c.fifo.pop_front().unwrap_or(0.0);
                }
            }
        }
        for (frame, value) in buffer.chunks_exact_mut(channels).zip(&self.out[..frames]) {
            frame.fill(*value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Params, FRAME};

    fn sine(rate: u32, hz: f32, len: usize, amplitude: f32) -> Vec<f32> {
        (0..len).map(|i| (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * amplitude).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn bypassed() -> Processor {
        let mut p = Processor::new(Params::default());
        p.set_bypass(true);
        p.reset();
        p
    }

    #[test]
    fn resampler_keeps_rate_ratio_and_level() {
        for (from, to) in [(16_000, 48_000), (48_000, 16_000), (44_100, 48_000), (48_000, 44_100)] {
            let input = sine(from, 440.0, from as usize, 0.5);
            let mut r = Resampler::new(from, to);
            let mut out = vec![0.0; r.max_output(input.len())];
            let mut n = 0;
            for chunk in input.chunks(441) {
                n += r.process(chunk, &mut out[n..]);
            }
            assert!((n as i64 - to as i64).abs() <= 2, "{from}->{to}: {n}");
            let level = rms(&out[to as usize / 10..n]) / rms(&input);
            assert!((level - 1.0).abs() < 0.03, "{from}->{to}: level {level}");
        }
    }

    #[test]
    fn downsampling_suppresses_aliases() {
        let input = sine(48_000, 12_000.0, 48_000, 0.5);
        let mut r = Resampler::new(48_000, 16_000);
        let mut out = vec![0.0; r.max_output(input.len())];
        let n = r.process(&input, &mut out);
        assert!(rms(&out[1600..n]) < 0.5 * 0.1, "12 kHz folds into the 16 kHz band");
    }

    #[test]
    fn native_rate_matches_the_mono_processor() {
        let left = sine(48_000, 300.0, FRAME * 8, 0.3);
        let right = sine(48_000, 500.0, FRAME * 8, 0.1);
        let mut buffer: Vec<f32> = left.iter().zip(&right).flat_map(|(l, r)| [*l, *r]).collect();
        let mono: Vec<f32> = left.iter().zip(&right).map(|(l, r)| (l + r) / 2.0).collect();
        let mut expected = vec![0.0; mono.len()];
        Processor::default().process(&mono, &mut expected);
        let mut device = DeviceProcessor::new(Processor::default(), 48_000, 2, 480);
        for block in buffer.chunks_mut(2 * 441) {
            device.process(block, |_| {});
        }
        for (frame, want) in buffer.as_chunks::<2>().0.iter().zip(&expected) {
            assert_eq!(*frame, [*want, *want]);
        }
    }

    #[test]
    fn other_rates_keep_block_length_and_signal() {
        for rate in [16_000, 44_100, 96_000] {
            let input = sine(rate, 400.0, rate as usize, 0.4);
            let mut device = DeviceProcessor::new(bypassed(), rate, 1, rate as usize / 100);
            let mut output = input.clone();
            let mut frames = 0;
            for (i, block) in output.chunks_mut(rate as usize / 100 + (rate as usize % 7)).enumerate() {
                device.process(block, |_| frames += 1);
                assert!(block.iter().all(|s| s.is_finite()), "block {i}");
            }
            assert!((frames as i64 - 100).abs() <= 1, "{rate}: {frames} filter frames for one second");
            let (start, len, delay) = (rate as usize / 10, rate as usize / 2, device.latency_frames());
            let reference = &input[start..start + len];
            let best = (delay.saturating_sub(8)..delay + 8)
                .map(|d| reference.iter().zip(&output[start + d..]).map(|(x, y)| (x - y).powi(2)).sum::<f32>())
                .fold(f32::MAX, f32::min);
            assert!(best / reference.iter().map(|x| x * x).sum::<f32>() < 0.01, "{rate}: output is not the delayed input");
        }
    }

    #[test]
    fn larger_block_than_announced_is_handled() {
        let mut device = DeviceProcessor::new(Processor::default(), 44_100, 2, 64);
        let mut buffer = vec![0.1; 2 * 4410];
        device.process(&mut buffer, |_| {});
        assert!(buffer.iter().all(|s| s.is_finite()));
    }
}
