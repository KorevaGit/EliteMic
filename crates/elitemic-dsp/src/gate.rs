use crate::FRAME_MS;

/// The level is learned fast during the first seconds of the speaker's speech, then follows
/// slowly: a shout or a laugh must not drag the threshold above their normal voice.
const LEARN_DB_PER_S: f32 = 10.0;
const LEARN_MS: f32 = 3000.0;
const RISE_DB_PER_S: f32 = 1.5;
/// Unless the louder voice lasts: this much speech more than a margin above the learned level
/// means that level belonged to somebody farther away (a neighbour who spoke first), and it
/// is learned fast again until the new voice is within the margin.
const RELEARN_MS: f32 = 700.0;
const RELEARN_LEAK: f32 = 0.25;
const FALL_DB_PER_S: f32 = 1.0;
const FRAME_S: f32 = FRAME_MS / 1000.0;
/// Once the speaker opened the gate, quieter parts of the same phrase keep it open: speech
/// spans 20-30 dB between a stressed vowel and a soft consonant or a trailing word. They
/// may be this far below the threshold, with a weaker speech score, for this long after
/// the last frame that was loud enough on its own.
const KEEP_DB: f32 = 10.0;
const KEEP_VAD: f32 = 0.4;
const KEEP_MS: f32 = 800.0;
/// What passes below the threshold (hold, rest of a phrase) is turned down the further below
/// it is: the speaker's soft syllables sit within a few dB of the threshold and stay, a
/// neighbour heard in the pauses between the speaker's words sits 7-25 dB below it and gets
/// too quiet for a transcriber to pick up words.
const SOFT_FREE_DB: f32 = 2.0;
const SOFT_SLOPE: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub vad_threshold: f32,
    pub floor_db: f32,
    pub margin_db: f32,
    pub hold_ms: f32,
    pub attenuation_db: f32,
    pub recovery_db_per_s: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            vad_threshold: 0.5,
            floor_db: -45.0,
            margin_db: 12.0,
            hold_ms: 200.0,
            attenuation_db: 60.0,
            recovery_db_per_s: 0.2,
        }
    }
}

impl Params {
    pub fn closed_gain(&self) -> f32 {
        10f32.powf(-self.attenuation_db.max(0.0) / 20.0)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Gate {
    speaker_db: Option<f32>,
    hold_left_ms: f32,
    since_near_ms: f32,
    learned_ms: f32,
    cut_db: f32,
    louder_ms: f32,
}

impl Gate {
    pub fn speaker_db(&self) -> Option<f32> {
        self.speaker_db
    }

    /// Starts from a level learned earlier, e.g. by a previous instance of the plugin.
    pub fn remember(speaker_db: f32) -> Self {
        Self { speaker_db: Some(speaker_db), hold_left_ms: 0.0, since_near_ms: 0.0, learned_ms: LEARN_MS, cut_db: 0.0, louder_ms: 0.0 }
    }

    /// Attenuation of the frame last passed to `update`, in dB (0 = untouched).
    pub fn cut_db(&self) -> f32 {
        self.cut_db
    }

    pub fn threshold_db(&self, params: &Params) -> f32 {
        self.speaker_db.map_or(params.floor_db, |s| (s - params.margin_db).max(params.floor_db))
    }

    pub fn update(&mut self, vad: f32, level_db: f32, params: &Params) -> bool {
        self.cut_db = 0.0;
        if params.vad_threshold <= 0.0 {
            return true;
        }
        let speech = vad >= params.vad_threshold && level_db >= params.floor_db;
        let threshold = self.threshold_db(params);
        let near = speech && level_db >= threshold;
        let speaker = self.speaker_db.unwrap_or(params.floor_db);
        if near {
            self.louder_ms = if level_db > speaker + params.margin_db {
                (self.louder_ms + FRAME_MS).min(2.0 * RELEARN_MS)
            } else {
                (self.louder_ms - RELEARN_LEAK * FRAME_MS).max(0.0)
            };
            let learning = self.learned_ms < LEARN_MS || self.louder_ms >= RELEARN_MS;
            let rise = if learning { LEARN_DB_PER_S } else { RISE_DB_PER_S };
            self.learned_ms = (self.learned_ms + FRAME_MS).min(LEARN_MS);
            let step = if level_db > speaker {
                (level_db - speaker).min(rise * FRAME_S)
            } else {
                -(speaker - level_db).min(FALL_DB_PER_S * FRAME_S)
            };
            self.speaker_db = Some(speaker + step);
            self.hold_left_ms = params.hold_ms;
            self.since_near_ms = 0.0;
        } else {
            self.since_near_ms = (self.since_near_ms + FRAME_MS).min(KEEP_MS + FRAME_MS);
            let same_phrase = self.hold_left_ms > 0.0
                && self.since_near_ms <= KEEP_MS
                && vad >= params.vad_threshold * KEEP_VAD
                && level_db >= (threshold - KEEP_DB).max(params.floor_db);
            if same_phrase {
                self.hold_left_ms = params.hold_ms;
            } else {
                if speech {
                    self.speaker_db = Some((speaker - params.recovery_db_per_s.max(0.0) * FRAME_S).max(params.floor_db));
                }
                self.hold_left_ms = (self.hold_left_ms - FRAME_MS).max(0.0);
            }
        }
        let open = near || self.hold_left_ms > 0.0;
        self.cut_db = if near {
            0.0
        } else if open {
            ((threshold - level_db - SOFT_FREE_DB).max(0.0) * SOFT_SLOPE).min(params.attenuation_db.max(0.0))
        } else {
            params.attenuation_db.max(0.0)
        };
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SILENCE: (f32, f32) = (0.0, -90.0);

    fn feed(gate: &mut Gate, params: &Params, (vad, level_db): (f32, f32), frames: usize) -> usize {
        (0..frames).filter(|_| gate.update(vad, level_db, params)).count()
    }

    fn trained(params: &Params, level_db: f32) -> Gate {
        let mut gate = Gate::default();
        feed(&mut gate, params, (0.99, level_db), 500);
        feed(&mut gate, params, SILENCE, 100);
        gate
    }

    #[test]
    fn stays_closed_below_floor_or_without_speech() {
        let params = Params::default();
        let mut gate = Gate::default();
        assert_eq!(feed(&mut gate, &params, (0.99, -60.0), 100), 0);
        assert_eq!(feed(&mut gate, &params, (0.1, -10.0), 100), 0);
        assert_eq!(gate.speaker_db(), None);
    }

    #[test]
    fn far_voice_passes_until_a_speaker_is_learned() {
        let params = Params::default();
        let mut gate = Gate::default();
        assert_eq!(feed(&mut gate, &params, (0.99, -40.0), 50), 50);
    }

    #[test]
    fn learns_near_speaker_and_rejects_quieter_voice() {
        let params = Params::default();
        let mut gate = trained(&params, -20.0);
        assert!((gate.speaker_db().unwrap() + 20.0).abs() < 0.1);
        assert_eq!(feed(&mut gate, &params, (0.99, -40.0), 500), 0, "voice 20 dB below the speaker is rejected");
        feed(&mut gate, &params, SILENCE, 100);
        assert_eq!(feed(&mut gate, &params, (0.99, -28.0), 100), 100, "voice within the margin passes");
    }

    #[test]
    fn short_loud_burst_barely_moves_the_reference() {
        let params = Params::default();
        let mut gate = trained(&params, -25.0);
        feed(&mut gate, &params, (0.99, -3.0), 30);
        assert!(gate.speaker_db().unwrap() < -21.9);
        feed(&mut gate, &params, SILENCE, 100);
        assert_eq!(feed(&mut gate, &params, (0.99, -25.0), 100), 100, "speaker still passes after the burst");
    }

    #[test]
    fn recovery_rate_trades_leak_against_lockout() {
        let locked = Params { recovery_db_per_s: 0.0, ..Params::default() };
        let mut gate = trained(&locked, -20.0);
        let learned = gate.speaker_db().unwrap();
        assert_eq!(feed(&mut gate, &locked, (0.99, -40.0), 60_000), 0);
        assert_eq!(gate.speaker_db().unwrap(), learned);

        let recovering = Params::default();
        let mut gate = trained(&recovering, -20.0);
        assert_eq!(feed(&mut gate, &recovering, (0.99, -40.0), 3_000), 0, "30 s of quieter speech still rejected");
        assert!(feed(&mut gate, &recovering, (0.99, -40.0), 3_000) > 0, "a minute of it gets through");
    }

    #[test]
    fn hold_keeps_gate_open_after_speech() {
        let params = Params::default();
        let mut gate = Gate::default();
        feed(&mut gate, &params, (0.99, -20.0), 10);
        let held = feed(&mut gate, &params, SILENCE, 100);
        let expected = (params.hold_ms / FRAME_MS) as usize;
        assert!(held + 1 >= expected && held <= expected, "held {held} frames, expected about {expected}");
    }

    #[test]
    fn loud_phrase_does_not_lock_out_the_normal_voice() {
        let params = Params::default();
        let mut gate = trained(&params, -30.0);
        feed(&mut gate, &params, (0.99, -8.0), 150);
        feed(&mut gate, &params, SILENCE, 100);
        assert_eq!(feed(&mut gate, &params, (0.99, -30.0), 100), 100, "normal voice passes after a shouted phrase");
    }

    #[test]
    fn sound_passing_below_the_threshold_is_turned_down_by_its_distance() {
        let params = Params::default();
        let mut gate = trained(&params, -20.0);
        let cut = |gate: &mut Gate, level_db: f32| {
            feed(gate, &params, (0.99, -20.0), 10);
            assert!(gate.update(0.99, level_db, &params));
            gate.cut_db()
        };
        assert_eq!(cut(&mut gate, -25.0), 0.0, "above the threshold");
        assert_eq!(cut(&mut gate, -34.0), 0.0, "the speaker's soft syllable just below it");
        assert!(cut(&mut gate, -40.0) >= 12.0, "a neighbour in the speaker's pause");
        feed(&mut gate, &params, (0.99, -20.0), 10);
        assert!(gate.update(0.0, -80.0, &params), "hold still counts as open");
        assert_eq!(gate.cut_db(), params.attenuation_db);
    }

    #[test]
    fn neighbour_who_spoke_first_is_replaced_by_the_speaker() {
        let params = Params::default();
        let mut gate = trained(&params, -40.0);
        feed(&mut gate, &params, (0.99, -18.0), 300);
        feed(&mut gate, &params, SILENCE, 100);
        assert_eq!(feed(&mut gate, &params, (0.99, -40.0), 300), 0, "the neighbour is rejected once the speaker has talked for 3 s");
    }

    #[test]
    fn quieter_rest_of_a_phrase_stays_open() {
        let params = Params::default();
        let mut gate = trained(&params, -20.0);
        feed(&mut gate, &params, (0.99, -20.0), 10);
        assert_eq!(feed(&mut gate, &params, (0.6, -38.0), 60), 60, "soft syllables right after a loud one pass");
        feed(&mut gate, &params, (0.99, -20.0), 10);
        let held = feed(&mut gate, &params, (0.99, -44.0), 60);
        assert!(held <= (params.hold_ms / FRAME_MS) as usize, "much quieter sound only gets the hold, got {held} frames");
    }

    #[test]
    fn neighbour_cannot_ride_on_the_speakers_phrase() {
        let params = Params::default();
        let mut gate = trained(&params, -20.0);
        feed(&mut gate, &params, (0.99, -20.0), 10);
        let passed = feed(&mut gate, &params, (0.99, -38.0), 1_000);
        let limit = ((KEEP_MS + params.hold_ms) / FRAME_MS) as usize;
        assert!(passed <= limit, "{passed} frames of a quieter voice passed after the speaker stopped");
        feed(&mut gate, &params, SILENCE, 100);
        assert_eq!(feed(&mut gate, &params, (0.99, -38.0), 500), 0, "and it does not open the gate by itself");
    }

    #[test]
    fn zero_vad_threshold_disables_gate() {
        let params = Params { vad_threshold: 0.0, ..Params::default() };
        let mut gate = Gate::default();
        assert_eq!(feed(&mut gate, &params, SILENCE, 10), 10);
    }
}
