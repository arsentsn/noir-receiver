//! The band analyser behind the tray mark: `../../EqAnalyser.swift`, which is itself the phone's
//! `EqAnalyser.kt`. Constants and formulae are theirs, and the reasons for them are written there.
//! `tests/eq.rs` holds this copy to the same assertions as `EqAnalyserCheck.swift`.
//!
//! Each block is stamped with when it will be heard, and the mark reads whatever is due.

use std::collections::VecDeque;
use std::f32::consts::PI;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::mark::SLATS;

/// One band per slat.
pub const BANDS: usize = SLATS;
pub type Levels = [f32; BANDS];

const LO_HZ: f32 = 60.0;
const HI_HZ: f32 = 12_000.0;
const STAGES: usize = 2;
/// How wide a swing fills a slat, around the band's own recent level.
const PER_BAND_WIDTH_DB: f32 = 16.0;
/// The absolute ceiling over the relative mapping, so a noise floor is not read as music.
const ABS_FLOOR_DB: f32 = -45.0;
const ABS_CEIL_DB: f32 = -25.0;
const BAND_MEMORY_SEC: f32 = 6.0;
/// What a silent band shows, so the mark never collapses mid-song.
pub const RESTING_LEVEL: f32 = 0.05;
const DECAY_MS: f32 = 200.0;
const AGC_TARGET_DB: f32 = -14.0;
const AGC_FALL_DB_PER_SEC: f32 = 4.0;
const GATE_DB: f32 = -60.0;
/// Derived: audio at the gate's own level lands exactly on the floor.
const AGC_MAX_LIFT_DB: f32 = ABS_FLOOR_DB - GATE_DB;

/// BS.1770's K-weighting: a shelf, then a highpass.
const K_SHELF_HZ: f64 = 1681.974450955533;
const K_SHELF_DB: f64 = 3.999843853973347;
const K_SHELF_Q: f64 = 0.7071752369554196;
const K_HIGHPASS_HZ: f64 = 38.13547087602444;
const K_HIGHPASS_Q: f64 = 0.5003270373238773;
const K_OFFSET_DB: f32 = -0.691;

/// Frames of levels kept: far more than the device ever holds.
const RING: usize = 64;

/// Octaves between adjacent band centres.
pub fn spacing_octaves() -> f32 {
    (HI_HZ / LO_HZ).log2() / (BANDS - 1) as f32
}

/// The Q at which the bands' −3 dB edges meet, so the spectrum is covered exactly once.
pub fn band_q() -> f32 {
    let r = 2f32.powf(spacing_octaves() / 2.0);
    (2f32.powf(1.0 / STAGES as f32) - 1.0).sqrt() / (r - 1.0 / r)
}

#[derive(Default)]
pub struct Analyser {
    dsp: Mutex<Dsp>,
    shown: Mutex<Shown>,
}

#[derive(Default)]
struct Shown {
    /// Oldest first, in slat order.
    ring: VecDeque<(Instant, Levels)>,
    last: Option<Levels>,
}

#[derive(Clone, Copy, Default)]
struct Biquad<T> {
    b: [T; 3],
    a: [T; 2],
    x: [T; 2],
    y: [T; 2],
}

macro_rules! biquad {
    ($t:ty) => {
        impl Biquad<$t> {
            fn step(&mut self, v: $t) -> $t {
                let out = self.b[0] * v + self.b[1] * self.x[0] + self.b[2] * self.x[1]
                    - self.a[0] * self.y[0]
                    - self.a[1] * self.y[1];
                self.x = [v, self.x[0]];
                self.y = [out, self.y[0]];
                out
            }
        }
    };
}
biquad!(f32);
biquad!(f64);

#[derive(Default)]
struct Dsp {
    rate: f32,
    /// One cycle of the lowest band: a shorter RMS would read high or low by where in the cycle
    /// it fell.
    block: usize,
    /// Mono samples waiting for a whole block, and when the first of them is heard.
    mono: Vec<f32>,
    heard: Option<Instant>,
    bands: [[Biquad<f32>; STAGES]; BANDS],
    /// Double, because the highpass's poles sit within 0.01 of the unit circle.
    k: [Biquad<f64>; 2],
    levels: Levels,
    agc_ref: f32,
    loudness: f32,
    /// Each band's own recent level; `None` until it has one.
    mean: [Option<f32>; BANDS],
    mean_sec: f32,
}

impl Analyser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Interleaved samples whose first is heard at `heard`.
    pub fn on_audio(&self, samples: &[f32], channels: usize, rate: f32, heard: Instant) {
        if channels == 0 || rate <= 0.0 {
            return;
        }
        let mut dsp = self.dsp.lock().unwrap();
        if dsp.rate != rate {
            dsp.reset(rate);
        }
        // Blocks do not line up with what the device asks for, so a part-block waits here. A gap
        // before this audio makes that remainder's time wrong, by less than a block.
        let waiting = Duration::from_secs_f32(dsp.mono.len() as f32 / rate);
        dsp.heard = heard.checked_sub(waiting).or(Some(heard));
        dsp.mono
            .extend(samples.chunks_exact(channels).map(|f| f.iter().sum::<f32>() / channels as f32));

        let block = dsp.block;
        let mono = std::mem::take(&mut dsp.mono);
        let mut blocks = mono.chunks_exact(block);
        for (i, samples) in blocks.by_ref().enumerate() {
            let at = dsp.heard.unwrap() + Duration::from_secs_f32((i * block) as f32 / rate);
            dsp.process(samples);
            // Band 0 is the bass and belongs on the bottom slat, which is the last.
            let mut levels = dsp.levels;
            levels.reverse();
            let mut shown = self.shown.lock().unwrap();
            if shown.ring.len() == RING {
                shown.ring.pop_front();
            }
            shown.ring.push_back((at, levels));
        }
        dsp.mono = blocks.remainder().to_vec();
    }

    /// What to show now, top slat first, or `None` if there has been no audio at all: the cue for
    /// the canned dance. A quiet passage is levels at rest, not `None`.
    pub fn levels(&self) -> Option<Levels> {
        let mut shown = self.shown.lock().unwrap();
        let now = Instant::now();
        if let Some(due) = shown.ring.iter().rposition(|(at, _)| *at <= now) {
            shown.last = Some(shown.ring[due].1);
            shown.ring.drain(..due);
        }
        if shown.ring.is_empty() {
            return shown.last;
        }
        Some(shown.last.unwrap_or([RESTING_LEVEL; BANDS]))
    }

    /// The last levels computed, due or not. For the tests, which feed seconds in an instant.
    pub fn newest_levels(&self) -> Option<Levels> {
        self.shown.lock().unwrap().ring.back().map(|(_, levels)| *levels)
    }

    /// The last block's K-weighted loudness, for the tests.
    pub fn loudness_db(&self) -> f32 {
        self.dsp.lock().unwrap().loudness
    }

    /// The stream ended: the next one starts from rest.
    pub fn stand_down(&self) {
        *self.shown.lock().unwrap() = Shown::default();
        *self.dsp.lock().unwrap() = Dsp::default();
    }
}

fn db(magnitude: f32) -> f32 {
    if magnitude <= 1e-9 { -190.0 } else { 20.0 * magnitude.log10() }
}

impl Dsp {
    fn reset(&mut self, rate: f32) {
        *self = Dsp {
            rate,
            block: ((rate / LO_HZ) as usize).max(1),
            levels: [RESTING_LEVEL; BANDS],
            agc_ref: -120.0,
            loudness: -120.0,
            ..Dsp::default()
        };
        let step = (HI_HZ / LO_HZ).ln() / (BANDS - 1) as f32;
        for (i, band) in self.bands.iter_mut().enumerate() {
            // Clamped under Nyquist, so a low rate cannot make a filter that blows up.
            let f0 = (LO_HZ * (step * i as f32).exp()).min(rate / 2.0 - 1.0);
            let w0 = 2.0 * PI * f0 / rate;
            let alpha = w0.sin() / (2.0 * band_q());
            let a0 = 1.0 + alpha;
            *band = [Biquad {
                b: [alpha / a0, 0.0, -alpha / a0],
                a: [-2.0 * w0.cos() / a0, (1.0 - alpha) / a0],
                ..Biquad::default()
            }; STAGES];
        }

        let rate = rate as f64;
        let k = (std::f64::consts::PI * K_SHELF_HZ / rate).tan();
        let vh = 10f64.powf(K_SHELF_DB / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0 = 1.0 + k / K_SHELF_Q + k * k;
        self.k[0].b = [
            (vh + vb * k / K_SHELF_Q + k * k) / a0,
            2.0 * (k * k - vh) / a0,
            (vh - vb * k / K_SHELF_Q + k * k) / a0,
        ];
        self.k[0].a = [2.0 * (k * k - 1.0) / a0, (1.0 - k / K_SHELF_Q + k * k) / a0];
        let k = (std::f64::consts::PI * K_HIGHPASS_HZ / rate).tan();
        let a0 = 1.0 + k / K_HIGHPASS_Q + k * k;
        self.k[1].b = [1.0, -2.0, 1.0];
        self.k[1].a = [2.0 * (k * k - 1.0) / a0, (1.0 - k / K_HIGHPASS_Q + k * k) / a0];
    }

    fn process(&mut self, mono: &[f32]) {
        let count = mono.len() as f32;
        let rms = (mono.iter().map(|v| v * v).sum::<f32>() / count).sqrt();
        let mut weighted = 0f64;
        for &v in mono {
            let shelved = self.k[0].step(v as f64);
            let y = self.k[1].step(shelved);
            weighted += y * y;
        }
        self.loudness = db((weighted / count as f64).sqrt() as f32) + K_OFFSET_DB;

        let dt = count / self.rate;
        // Up at once, down linearly.
        self.agc_ref = self.loudness.max(self.agc_ref - AGC_FALL_DB_PER_SEC * dt).max(-120.0);
        let lift = (AGC_TARGET_DB - self.agc_ref).clamp(0.0, AGC_MAX_LIFT_DB);
        let fall = 1.0 - (-dt * 1000.0 / DECAY_MS).exp();

        // Silence costs one RMS rather than the whole bank, and reads as rest.
        let gated = db(rms) < GATE_DB;
        if !gated {
            self.mean_sec += dt;
        }
        // The plain average until there is `BAND_MEMORY_SEC` of it, then a moving one.
        let weight = (1.0 - (-dt / BAND_MEMORY_SEC).exp()).max(dt / self.mean_sec.max(dt));
        for i in 0..BANDS {
            let target = if gated {
                RESTING_LEVEL
            } else {
                let mut sum = 0f32;
                for &v in mono {
                    let y = self.bands[i].iter_mut().fold(v, |v, stage| stage.step(v));
                    sum += y * y;
                }
                let level = db((sum / count).sqrt());
                let mean = self.mean[i].map_or(level, |m| m + (level - m) * weight);
                self.mean[i] = Some(mean);
                let shape = 0.5 + (level - mean) / PER_BAND_WIDTH_DB;
                let ceiling = (level + lift - ABS_FLOOR_DB) / (ABS_CEIL_DB - ABS_FLOOR_DB);
                shape.min(ceiling).clamp(0.0, 1.0) * (1.0 - RESTING_LEVEL) + RESTING_LEVEL
            };
            let current = self.levels[i];
            self.levels[i] =
                if target >= current { target } else { current + (target - current) * fall };
        }
    }
}
