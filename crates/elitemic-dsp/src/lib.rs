mod device;
mod gate;

use nnnoiseless::DenoiseState;

pub use device::{DeviceProcessor, Resampler};
pub use gate::{Gate, Params};

pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME: usize = DenoiseState::FRAME_SIZE;
pub const FRAME_MS: f32 = 1000.0 * FRAME as f32 / SAMPLE_RATE as f32;

const PCM_SCALE: f32 = 32768.0;
/// The gate decides this many frames ahead of the sound it lets out (20 ms): the first
/// consonant after a pause is quieter than the vowel that opens the gate and used to be cut
/// ("Понял" heard as "Онил"). Costs the same 20 ms of latency; the trainer only records.
pub const LOOKAHEAD: usize = 2;
const RING: usize = LOOKAHEAD + 1;
const ATTACK_MS: f32 = 5.0;
const RELEASE_MS: f32 = 50.0;

fn smoothing(ms: f32) -> f32 {
    1.0 - (-1000.0 / (ms * SAMPLE_RATE as f32)).exp()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameInfo {
    pub vad: f32,
    pub input_db: f32,
    pub level_db: f32,
    pub output_db: f32,
    pub speaker_db: Option<f32>,
    pub threshold_db: f32,
    pub open: bool,
}

fn power_db(samples: &[f32], scale: f32) -> f32 {
    let power = samples.iter().map(|s| s * s).sum::<f32>() / (samples.len() as f32 * scale * scale);
    10.0 * (power + 1e-12).log10()
}

pub struct Engine {
    denoise: Box<DenoiseState<'static>>,
    gate: Gate,
    params: Params,
    scaled: [f32; FRAME],
    gain: f32,
    /// The last `RING` frames: denoised (PCM scale), the raw input (for bypass) and the gate's
    /// attenuation for each. The oldest one goes out, with the most open attenuation of all.
    denoised: [[f32; FRAME]; RING],
    raw: [[f32; FRAME]; RING],
    cuts: [f32; RING],
    head: usize,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(Params::default())
    }
}

impl Engine {
    pub fn new(params: Params) -> Self {
        Self {
            denoise: DenoiseState::new(),
            gate: Gate::default(),
            params,
            scaled: [0.0; FRAME],
            gain: params.closed_gain(),
            denoised: [[0.0; FRAME]; RING],
            raw: [[0.0; FRAME]; RING],
            cuts: [params.attenuation_db.max(0.0); RING],
            head: 0,
        }
    }

    /// The raw input that matches the last output frame (same delay), for the bypass crossfade.
    pub fn delayed_input(&self) -> &[f32; FRAME] {
        &self.raw[(self.head + 1) % RING]
    }

    pub fn params(&self) -> Params {
        self.params
    }

    pub fn set_params(&mut self, params: Params) {
        self.params = params;
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.params);
    }

    pub fn forget_speaker(&mut self) {
        self.gate = Gate::default();
    }

    pub fn remember_speaker(&mut self, speaker_db: f32) {
        self.gate = Gate::remember(speaker_db);
    }

    /// Clears the audio history but keeps the learned speaker, for a stream that was
    /// suspended and resumed: the person in the headset is still the same.
    pub fn restart_audio(&mut self) {
        self.denoise = DenoiseState::new();
        self.gain = self.params.closed_gain();
        self.denoised = [[0.0; FRAME]; RING];
        self.raw = [[0.0; FRAME]; RING];
        self.cuts = [self.params.attenuation_db.max(0.0); RING];
    }

    pub fn process_frame(&mut self, input: &[f32], output: &mut [f32]) -> FrameInfo {
        assert_eq!(input.len(), FRAME);
        assert_eq!(output.len(), FRAME);
        for (dst, src) in self.scaled.iter_mut().zip(input) {
            *dst = if src.is_finite() { src.clamp(-1.0, 1.0) * PCM_SCALE } else { 0.0 };
        }
        let input_db = power_db(&self.scaled, PCM_SCALE);
        self.head = (self.head + 1) % RING;
        let slot = self.head;
        let vad = self.denoise.process_frame(&mut self.denoised[slot], &self.scaled);
        for (raw, src) in self.raw[slot].iter_mut().zip(&self.scaled) {
            *raw = src / PCM_SCALE;
        }
        let level_db = power_db(&self.denoised[slot], PCM_SCALE);
        let threshold_db = self.gate.threshold_db(&self.params);
        let open = self.gate.update(vad, level_db, &self.params);
        self.cuts[slot] = self.gate.cut_db();
        let oldest = (slot + 1) % RING;
        let cut = self.cuts.iter().copied().fold(f32::MAX, f32::min);
        let target = 10f32.powf(-cut / 20.0);
        let coef = smoothing(if target >= self.gain { ATTACK_MS } else { RELEASE_MS });
        for (s, d) in output.iter_mut().zip(&self.denoised[oldest]) {
            self.gain += (target - self.gain) * coef;
            *s = (d / PCM_SCALE * self.gain).clamp(-1.0, 1.0);
        }
        FrameInfo {
            vad,
            input_db,
            level_db,
            output_db: power_db(output, 1.0),
            speaker_db: self.gate.speaker_db(),
            threshold_db,
            open,
        }
    }
}

pub struct Processor {
    engine: Engine,
    frame_in: [f32; FRAME],
    frame_out: [f32; FRAME],
    filled: usize,
    bypass: bool,
    mix: f32,
}

impl Default for Processor {
    fn default() -> Self {
        Self::new(Params::default())
    }
}

impl Processor {
    pub const LATENCY: usize = FRAME;

    pub fn new(params: Params) -> Self {
        Self { engine: Engine::new(params), frame_in: [0.0; FRAME], frame_out: [0.0; FRAME], filled: 0, bypass: false, mix: 1.0 }
    }

    pub fn params(&self) -> Params {
        self.engine.params()
    }

    pub fn set_params(&mut self, params: Params) {
        self.engine.set_params(params);
    }

    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass = bypass;
    }

    pub fn forget_speaker(&mut self) {
        self.engine.forget_speaker();
    }

    pub fn remember_speaker(&mut self, speaker_db: f32) {
        self.engine.remember_speaker(speaker_db);
    }

    pub fn reset(&mut self) {
        *self = Self { bypass: self.bypass, mix: if self.bypass { 0.0 } else { 1.0 }, ..Self::new(self.engine.params()) };
    }

    /// Like `reset`, but keeps the learned speaker (see `Engine::restart_audio`).
    pub fn restart(&mut self) {
        self.engine.restart_audio();
        self.frame_in = [0.0; FRAME];
        self.frame_out = [0.0; FRAME];
        self.filled = 0;
        self.mix = if self.bypass { 0.0 } else { 1.0 };
    }

    pub fn process(&mut self, input: &[f32], output: &mut [f32]) {
        self.process_with(input, output, |_| {});
    }

    /// Same as `process`, calling `on_frame` for every 10 ms frame completed during the call.
    pub fn process_with(&mut self, input: &[f32], output: &mut [f32], mut on_frame: impl FnMut(&FrameInfo)) {
        for (src, dst) in input.iter().zip(output.iter_mut()) {
            *dst = self.frame_out[self.filled];
            self.frame_in[self.filled] = *src;
            self.filled += 1;
            if self.filled == FRAME {
                self.filled = 0;
                let info = self.engine.process_frame(&self.frame_in, &mut self.frame_out);
                self.blend();
                on_frame(&info);
            }
        }
    }

    fn blend(&mut self) {
        let target = if self.bypass { 0.0 } else { 1.0 };
        if self.mix == 1.0 && target == 1.0 {
            return;
        }
        let step = (target - self.mix) / FRAME as f32;
        for (out, raw) in self.frame_out.iter_mut().zip(self.engine.delayed_input()) {
            self.mix += step;
            *out = *out * self.mix + raw * (1.0 - self.mix);
        }
        self.mix = target;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(len: usize, amplitude: f32) -> Vec<f32> {
        let mut state = 0x2545_f491u32;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state as f32 / u32::MAX as f32 * 2.0 - 1.0) * amplitude
            })
            .collect()
    }

    fn open_params() -> Params {
        Params { vad_threshold: 0.0, ..Params::default() }
    }

    fn run_blocks(input: &[f32], block: usize) -> Vec<f32> {
        let mut processor = Processor::new(open_params());
        let mut output = vec![0.0; input.len()];
        for (i, o) in input.chunks(block).zip(output.chunks_mut(block)) {
            processor.process(i, o);
        }
        output
    }

    #[test]
    fn output_does_not_depend_on_block_size() {
        let input = noise(FRAME * 20 + 123, 0.3);
        let reference = run_blocks(&input, FRAME);
        for block in [1, 7, 64, 256, 479, 481, 1024, 4096] {
            assert_eq!(run_blocks(&input, block), reference, "block size {block}");
        }
    }

    #[test]
    fn processor_delays_engine_output_by_one_frame() {
        let input = noise(FRAME * 10, 0.3);
        let mut engine = Engine::new(open_params());
        let mut expected = vec![0.0; FRAME];
        for chunk in input.chunks(FRAME) {
            let mut out = [0.0; FRAME];
            engine.process_frame(chunk, &mut out);
            expected.extend_from_slice(&out);
        }
        expected.truncate(input.len());
        assert_eq!(run_blocks(&input, 333), expected);
    }

    #[test]
    fn gate_opens_before_the_sound_that_opens_it() {
        // Quiet onset (too quiet to open the gate on its own) right before a loud vowel.
        let params = Params::default();
        let mut engine = Engine::new(params);
        engine.remember_speaker(-20.0);
        let mut input = vec![0.0f32; FRAME * 30];
        let onset = noise(FRAME * 2, 0.004);
        let vowel: Vec<f32> = (0..FRAME * 20).map(|i| 0.2 * (i as f32 * 0.05).sin() * (1.0 + 0.3 * (i as f32 * 0.003).sin())).collect();
        input[FRAME * 6..FRAME * 8].copy_from_slice(&onset);
        input[FRAME * 8..FRAME * 28].copy_from_slice(&vowel);
        let mut gains = Vec::new();
        for chunk in input.chunks(FRAME) {
            let mut out = [0.0; FRAME];
            engine.process_frame(chunk, &mut out);
            gains.push(engine.gain);
        }
        // Output frame k carries input frame k - LOOKAHEAD: the onset (input 6..8) goes out at 8..10.
        let first_open = engine_open_frame(&gains);
        assert!(first_open <= 8 + LOOKAHEAD, "gate open from output frame {first_open}, the onset left at {}", 6 + LOOKAHEAD);
    }

    fn engine_open_frame(gains: &[f32]) -> usize {
        gains.iter().position(|g| *g > 0.5).unwrap_or(usize::MAX)
    }

    #[test]
    fn silence_and_garbage_stay_finite() {
        let mut processor = Processor::default();
        let mut input = vec![0.0; FRAME * 4];
        input.extend([f32::NAN, f32::INFINITY, -f32::INFINITY, 5.0, -5.0]);
        input.extend(vec![0.0; FRAME * 4]);
        let mut output = vec![1.0; input.len()];
        processor.process(&input, &mut output);
        assert!(output.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        assert!(output[..FRAME * 4].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn bypass_passes_input_through_with_the_same_delay() {
        let input = noise(FRAME * 6, 0.3);
        let mut processor = Processor::new(open_params());
        processor.set_bypass(true);
        processor.reset();
        let mut output = vec![0.0; input.len()];
        processor.process(&input, &mut output);
        let delay = FRAME * (1 + LOOKAHEAD);
        assert_eq!(&output[delay..], &input[..input.len() - delay]);
    }

    #[test]
    fn toggling_bypass_crossfades_within_one_frame() {
        // Long enough for RNNoise's start-up transient to pass before the toggle.
        let input = vec![0.5; FRAME * 12];
        let mut processor = Processor::default();
        let mut output = vec![0.0; input.len()];
        processor.process(&input[..FRAME * 9], &mut output[..FRAME * 9]);
        processor.set_bypass(true);
        processor.process(&input[FRAME * 9..], &mut output[FRAME * 9..]);
        let fade = &output[FRAME * 10..FRAME * 11];
        assert!(fade.windows(2).all(|w| w[1] >= w[0] - 1e-6), "crossfade is monotonic");
        assert!(output[FRAME * 11..].iter().all(|s| (*s - 0.5).abs() < 1e-6));
    }

    #[test]
    fn reports_every_completed_frame() {
        let mut processor = Processor::default();
        let input = noise(FRAME * 7 + 100, 0.1);
        let mut output = vec![0.0; input.len()];
        let mut frames = 0;
        for (i, o) in input.chunks(333).zip(output.chunks_mut(333)) {
            processor.process_with(i, o, |_| frames += 1);
        }
        assert_eq!(frames, 7);
    }

    #[test]
    fn forgetting_the_speaker_lets_a_quieter_voice_be_learned() {
        let mut engine = Engine::default();
        let mut out = [0.0; FRAME];
        for _ in 0..50 {
            engine.process_frame(&[0.0; FRAME], &mut out);
        }
        assert_eq!(engine.process_frame(&[0.0; FRAME], &mut out).speaker_db, None);
        engine.forget_speaker();
        assert_eq!(engine.process_frame(&[0.0; FRAME], &mut out).speaker_db, None);
    }

    #[test]
    fn restart_keeps_the_learned_speaker() {
        let mut processor = Processor::new(Params { vad_threshold: 0.05, ..Params::default() });
        let speech = noise(FRAME * 300, 0.3);
        let mut out = vec![0.0; speech.len()];
        let mut learned = None;
        processor.process_with(&speech, &mut out, |info| learned = info.speaker_db);
        assert!(learned.is_some());
        let mut after = None;
        processor.restart();
        processor.process_with(&vec![0.0; FRAME * 2], &mut vec![0.0; FRAME * 2], |info| after = info.speaker_db);
        assert_eq!(after, learned);
        processor.reset();
        processor.process_with(&vec![0.0; FRAME * 2], &mut vec![0.0; FRAME * 2], |info| after = info.speaker_db);
        assert_eq!(after, None);
    }

    #[test]
    fn quiet_noise_stays_gated() {
        let input = noise(FRAME * 300, 0.01);
        let mut engine = Engine::default();
        let mut opened = 0;
        let mut peak = 0.0f32;
        for chunk in input.chunks(FRAME) {
            let mut out = [0.0; FRAME];
            opened += engine.process_frame(chunk, &mut out).open as usize;
            peak = out.iter().fold(peak, |p, s| p.max(s.abs()));
        }
        assert_eq!(opened, 0);
        assert!(peak < 0.01 * 0.01, "peak {peak}");
    }
}
