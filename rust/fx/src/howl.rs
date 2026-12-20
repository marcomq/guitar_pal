//! Finds acoustic feedback ("howling") in the microphone signal, and decides where the notches go.
//!
//! [`Detector`] looks at a 4096-point spectrum every 10 ms. A peak counts as howling when all of these hold
//! (criteria after van Waterschoot & Moonen, "Comparative evaluation of howling detection criteria in
//! notch-filter-based howling suppression", AES 2010):
//! - it stands far above the spectrum's mean (PAPR) and above an absolute level (PTPR);
//! - it has no harmonics and is no harmonic itself (PHPR): howling is close to a pure sine, while every guitar
//!   note has overtones. A howl loud enough to clip the microphone grows odd harmonics of its own (but no 2nd,
//!   which a guitar note always has), so a loud peak needs to stand less far above its 3rd;
//! - it stays at its frequency over many frames and grows, or holds its level (IPMP): a plucked note decays.
//!
//! [`Suppressor`] turns detections into notches: a new howl gets a notch, one that goes on deepens it in 3 dB
//! steps, and after some quiet seconds a notch flattens out, down to a rest it keeps (the howl's frequency is a
//! property of the room and comes back), or at the lowest strength all the way, freeing its slot. If a howl
//! still goes on at full depth, the output is pulled down for a moment.
//!
//! How hard both work is one knob, the strength 0..1 ([`Tuning`]): from late, shallow notches that go away
//! again to quick, deep notches that stay.
//!
//! Shared module: near the same as trippy-synth `synth-core/src/feedback.rs`; a change here belongs there too.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use crate::params::{NOTCHES, Params};

pub const FFT_SIZE: usize = 4096;
const LOW_HZ: f32 = 70.0;
/// Peaks up to here are checked; harmonics above the spectrum's end are not looked at.
const HIGH_HZ: f32 = 16_000.0;
/// The spectrum's mean is taken up to here, where a guitar still has energy.
const MEAN_HIGH_HZ: f32 = 8_000.0;
/// PTPR: below this a peak is no threat.
const MIN_LEVEL_DB: f32 = -50.0;
/// PAPR: how far a peak must stand above the band's mean power.
const MIN_PAPR_DB: f32 = 15.0;
/// PHPR: how far a peak must stand above its harmonics and subharmonics.
const MIN_PHPR_DB: f32 = 15.0;
/// From this level on, a peak may clip, and `CLIPPED_PHPR_DB` above its 3rd harmonic is enough.
const CLIPPED_DB: f32 = -20.0;
const CLIPPED_PHPR_DB: f32 = 6.0;
/// IPMP: a peak must persist `Tuning::min_frames`; it then must have grown by `GROWTH_DB`, or after
/// `Tuning::steady_frames` not have fallen more than `STEADY_DB` below its maximum.
const GROWTH_DB: f32 = 3.0;
const STEADY_DB: f32 = 2.0;
/// The strength when nothing else is set.
pub const DEFAULT_STRENGTH: f32 = 0.6;

/// What the strength 0..1 sets, from gentle to hard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    pub min_frames: u32,
    pub steady_frames: u32,
    pub first_depth_db: f32,
    pub max_depth_db: f32,
    pub hold_s: f32,
    /// Share of its deepest depth a released notch keeps; 0 releases it.
    pub rest: f32,
    pub deepen_every_s: f32,
    pub duck_db: f32,
}

impl Tuning {
    pub fn new(strength: f32) -> Self {
        let s = strength.clamp(0.0, 1.0);
        let lerp = |a: f32, b: f32| a + (b - a) * s;
        Self {
            min_frames: lerp(28.0, 8.0).round() as u32,
            steady_frames: lerp(70.0, 25.0).round() as u32,
            first_depth_db: lerp(3.0, 12.0),
            max_depth_db: lerp(12.0, 30.0),
            hold_s: lerp(3.0, 15.0),
            rest: lerp(0.0, 0.6),
            deepen_every_s: lerp(0.25, 0.08),
            duck_db: lerp(-6.0, -15.0),
        }
    }
}

impl Default for Tuning {
    fn default() -> Self {
        Self::new(DEFAULT_STRENGTH)
    }
}
const MAX_MISSED: u32 = 8;
const MAX_PEAKS: usize = 8;
const MAX_TRACKS: usize = 16;

/// A howl found in the last frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Howl {
    pub freq: f32,
    pub level_db: f32,
}

#[derive(Clone, Copy)]
struct Track {
    freq: f32,
    first_db: f32,
    max_db: f32,
    last_db: f32,
    frames: u32,
    /// Frames in a row the peak was not found; a strum may hide it for a moment.
    missed: u32,
}

pub struct Detector {
    sample_rate: f32,
    hop: usize,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// The last `FFT_SIZE` samples, oldest at `pos`.
    history: Vec<f32>,
    pos: usize,
    since_hop: usize,
    frame: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    db: Vec<f32>,
    tracks: Vec<Track>,
    norm: f32,
    tuning: Tuning,
}

impl Detector {
    pub fn new(sample_rate: f32) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        let window: Vec<f32> =
            (0..FFT_SIZE).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT_SIZE as f32).cos()).collect();
        // A full-scale sine then reads 0 dB.
        let norm = window.iter().sum::<f32>() / 2.0;
        Self {
            sample_rate,
            hop: (sample_rate / 100.0) as usize,
            frame: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window,
            history: vec![0.0; FFT_SIZE],
            pos: 0,
            since_hop: 0,
            db: vec![-200.0; FFT_SIZE / 2 + 1],
            tracks: Vec::with_capacity(MAX_TRACKS),
            norm,
            tuning: Tuning::default(),
        }
    }

    pub fn set_strength(&mut self, strength: f32) {
        self.tuning = Tuning::new(strength);
    }

    /// Seconds between two frames.
    pub fn hop_seconds(&self) -> f32 {
        self.hop as f32 / self.sample_rate
    }

    /// Feeds microphone samples; `frame` is called after each analysed frame with the howls found in it
    /// (possibly none).
    pub fn push(&mut self, samples: &[f32], mut frame: impl FnMut(&[Howl])) {
        let mut found = [Howl { freq: 0.0, level_db: 0.0 }; MAX_PEAKS];
        for &x in samples {
            self.history[self.pos] = x;
            self.pos = (self.pos + 1) % FFT_SIZE;
            self.since_hop += 1;
            if self.since_hop >= self.hop {
                self.since_hop = 0;
                let n = self.analyse(&mut found);
                frame(&found[..n]);
            }
        }
    }

    fn analyse(&mut self, found: &mut [Howl; MAX_PEAKS]) -> usize {
        for i in 0..FFT_SIZE {
            self.frame[i] = self.history[(self.pos + i) % FFT_SIZE] * self.window[i];
        }
        if self.fft.process_with_scratch(&mut self.frame, &mut self.spectrum, &mut self.scratch).is_err() {
            return 0;
        }
        for (d, c) in self.db.iter_mut().zip(&self.spectrum) {
            *d = 10.0 * (c.norm_sqr() / (self.norm * self.norm) + 1e-20).log10();
        }
        let bin_hz = self.sample_rate / FFT_SIZE as f32;
        let lo = (LOW_HZ / bin_hz) as usize;
        let hi = ((HIGH_HZ / bin_hz) as usize).min(self.db.len() - 3);
        let mean_hi = ((MEAN_HIGH_HZ / bin_hz) as usize).min(hi);
        let mean = self.db[lo..mean_hi].iter().map(|d| 10f32.powf(d / 10.0)).sum::<f32>() / (mean_hi - lo) as f32;
        let mean_db = 10.0 * (mean + 1e-20).log10();

        let mut peaks = [(0usize, f32::MIN); MAX_PEAKS];
        let mut count = 0;
        for k in lo.max(2)..hi {
            let d = self.db[k];
            if d < MIN_LEVEL_DB || d - mean_db < MIN_PAPR_DB {
                continue;
            }
            if !(d > self.db[k - 1] && d >= self.db[k + 1] && d > self.db[k - 2] && d >= self.db[k + 2]) {
                continue;
            }
            if !self.is_pure(k) {
                continue;
            }
            if count < MAX_PEAKS {
                peaks[count] = (k, d);
                count += 1;
            } else if let Some(min) = peaks.iter_mut().min_by(|a, b| a.1.total_cmp(&b.1)).filter(|m| m.1 < d) {
                *min = (k, d);
            }
        }

        self.tracks.iter_mut().for_each(|t| t.missed += 1);
        let mut n = 0;
        for &(k, d) in &peaks[..count] {
            let freq = self.interpolate(k) * bin_hz;
            let track = match self.tracks.iter().position(|t| (t.freq / freq - 1.0).abs() < 0.015) {
                Some(i) => {
                    let t = &mut self.tracks[i];
                    t.freq = freq;
                    t.last_db = d;
                    t.max_db = t.max_db.max(d);
                    t.frames += 1;
                    t.missed = 0;
                    *t
                }
                None if self.tracks.len() < MAX_TRACKS => {
                    let t = Track { freq, first_db: d, max_db: d, last_db: d, frames: 1, missed: 0 };
                    self.tracks.push(t);
                    t
                }
                None => continue,
            };
            let grows = track.frames >= self.tuning.min_frames && track.last_db - track.first_db >= GROWTH_DB;
            let holds = track.frames >= self.tuning.steady_frames && track.max_db - track.last_db <= STEADY_DB;
            if grows || holds {
                found[n] = Howl { freq, level_db: d };
                n += 1;
            }
        }
        self.tracks.retain(|t| t.missed <= MAX_MISSED);
        n
    }

    /// PHPR: the peak at bin `k` stands clear of its 2nd and 3rd harmonics (where they lie in the spectrum) and
    /// of its subharmonics.
    fn is_pure(&self, k: usize) -> bool {
        let len = self.db.len();
        let around =
            |c: usize| self.db[c.saturating_sub(2)..=(c + 2).min(len - 1)].iter().fold(f32::MIN, |a, &b| a.max(b));
        let d = self.db[k];
        let clear_by = |c: usize, min: f32| c + 2 >= len || d - around(c) >= min;
        let clear = |c: usize| clear_by(c, MIN_PHPR_DB);
        let third = if d >= CLIPPED_DB { CLIPPED_PHPR_DB } else { MIN_PHPR_DB };
        clear(2 * k) && clear_by(3 * k, third) && (k / 2 < 4 || clear(k / 2)) && (k / 3 < 4 || clear(k / 3))
    }

    /// The peak's position in bins, refined by a parabola through its neighbours.
    fn interpolate(&self, k: usize) -> f32 {
        let (a, b, c) = (self.db[k - 1], self.db[k], self.db[k + 1]);
        let denom = a - 2.0 * b + c;
        if denom.abs() < 1e-9 { k as f32 } else { k as f32 + 0.5 * (a - c) / denom }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub freq: f32,
    pub depth_db: f32,
    /// Seconds until the notch starts to flatten out.
    hold: f32,
    since_deepened: f32,
    /// How often the howl came back after its notch was released; each time it is held twice as long.
    strikes: u32,
    max_depth_db: f32,
}

/// A released notch, remembered for a while: if the howl comes back, its notch starts where it was.
#[derive(Clone, Copy)]
struct Memory {
    freq: f32,
    depth_db: f32,
    strikes: u32,
    age: f32,
}

const STEP_DB: f32 = 3.0;
const MAX_HOLD_S: f32 = 60.0;
const FORGET_S: f32 = 120.0;
const RELEASE_DB_PER_S: f32 = 2.0;
/// Howls within a semitone share a notch.
const SAME_RATIO: f32 = 1.059;
/// A howl further off its notch's centre than this moves the notch: 0.5 % off, an 18 dB notch still cuts 16.8 dB,
/// 2 % off only 10.5 dB.
const FOLLOW_RATIO: f32 = 1.005;
const DUCK_HOLD_S: f32 = 2.0;
const DUCK_RELEASE_DB_PER_S: f32 = 6.0;

#[derive(Default)]
pub struct Suppressor {
    slots: [Option<Slot>; NOTCHES],
    memory: [Option<Memory>; NOTCHES],
    duck_db: f32,
    duck_hold: f32,
    tuning: Tuning,
}

impl Suppressor {
    pub fn set_strength(&mut self, strength: f32) {
        self.tuning = Tuning::new(strength);
    }

    pub fn slots(&self) -> &[Option<Slot>; NOTCHES] {
        &self.slots
    }

    pub fn duck_db(&self) -> f32 {
        self.duck_db
    }

    pub fn howl(&mut self, h: &Howl) {
        let t = self.tuning;
        let same = |f: f32| (f / h.freq).max(h.freq / f) < SAME_RATIO;
        if let Some(slot) = self.slots.iter_mut().flatten().find(|s| same(s.freq)) {
            slot.hold = slot.hold.max(hold_for(t.hold_s, slot.strikes));
            if (slot.freq / h.freq).max(h.freq / slot.freq) > FOLLOW_RATIO {
                slot.freq = h.freq;
            }
            if slot.since_deepened >= t.deepen_every_s {
                slot.since_deepened = 0.0;
                if slot.depth_db >= t.max_depth_db {
                    self.duck_db = t.duck_db;
                    self.duck_hold = DUCK_HOLD_S;
                } else {
                    slot.depth_db = (slot.depth_db + STEP_DB).min(t.max_depth_db);
                    slot.max_depth_db = slot.max_depth_db.max(slot.depth_db);
                }
            }
            return;
        }
        let back = self.memory.iter_mut().find(|m| m.is_some_and(|m| same(m.freq))).and_then(Option::take);
        let (depth_db, strikes) =
            back.map_or((t.first_depth_db, 0), |m| (m.depth_db.min(t.max_depth_db), m.strikes + 1));
        let new = Slot {
            freq: h.freq,
            depth_db,
            hold: hold_for(t.hold_s, strikes),
            since_deepened: 0.0,
            strikes,
            max_depth_db: depth_db,
        };
        let target = match self.slots.iter().position(Option::is_none) {
            Some(free) => free,
            // All taken: the notch closest to being released makes way.
            None => (0..NOTCHES)
                .min_by(|&a, &b| {
                    let key = |i: usize| self.slots[i].map_or(0.0, |s| s.hold + s.depth_db);
                    key(a).total_cmp(&key(b))
                })
                .unwrap_or(0),
        };
        self.slots[target] = Some(new);
    }

    /// Advances time by `dt` seconds: holds run down, released notches flatten out to their rest, the duck
    /// recovers.
    pub fn tick(&mut self, dt: f32) {
        let rest = self.tuning.rest;
        for slot in &mut self.slots {
            if let Some(s) = slot {
                s.since_deepened += dt;
                if s.hold > 0.0 {
                    s.hold -= dt;
                    continue;
                }
                let floor = rest * s.max_depth_db;
                s.depth_db = (s.depth_db - RELEASE_DB_PER_S * dt).max(floor);
                if s.depth_db <= 0.0 {
                    let m = Memory { freq: s.freq, depth_db: s.max_depth_db, strikes: s.strikes, age: 0.0 };
                    let oldest = (0..NOTCHES)
                        .max_by(|&a, &b| {
                            let age = |i: usize| self.memory[i].map_or(f32::MAX, |m| m.age);
                            age(a).total_cmp(&age(b))
                        })
                        .unwrap_or(0);
                    self.memory[oldest] = Some(m);
                    *slot = None;
                }
            }
        }
        for m in &mut self.memory {
            if let Some(mem) = m {
                mem.age += dt;
                if mem.age > FORGET_S {
                    *m = None;
                }
            }
        }
        if self.duck_hold > 0.0 {
            self.duck_hold -= dt;
        } else {
            self.duck_db = (self.duck_db + DUCK_RELEASE_DB_PER_S * dt).min(0.0);
        }
    }

    /// Forgets all notches; the strength stays.
    pub fn clear(&mut self) {
        *self = Self { tuning: self.tuning, ..Self::default() };
    }

    /// Writes the notches and the duck into the audio thread's parameters.
    pub fn apply(&self, params: &Params) {
        for (slot, notch) in self.slots.iter().zip(&params.notches) {
            match slot {
                Some(s) => {
                    notch.freq.set(s.freq);
                    notch.depth_db.set(s.depth_db);
                }
                None => notch.depth_db.set(0.0),
            }
        }
        params.duck_db.set(self.duck_db);
    }
}

fn hold_for(hold_s: f32, strikes: u32) -> f32 {
    (hold_s * 2f32.powi(strikes.min(8) as i32)).min(MAX_HOLD_S)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gentle() -> Suppressor {
        let mut s = Suppressor::default();
        s.set_strength(0.0);
        s
    }

    #[test]
    fn a_new_howl_takes_a_slot_and_deepens_while_it_goes_on() {
        let mut s = Suppressor::default();
        let t = Tuning::default();
        let h = Howl { freq: 1234.0, level_db: -10.0 };
        s.howl(&h);
        assert_eq!(s.slots()[0].unwrap().depth_db, t.first_depth_db);
        for _ in 0..200 {
            s.tick(0.01);
            s.howl(&Howl { freq: 1240.0, ..h });
        }
        assert_eq!(s.slots().iter().flatten().count(), 1);
        assert_eq!(s.slots()[0].unwrap().depth_db, t.max_depth_db);
        assert!(s.duck_db() < 0.0);
    }

    #[test]
    fn at_the_lowest_strength_a_quiet_notch_is_released() {
        let mut s = gentle();
        let t = Tuning::new(0.0);
        s.howl(&Howl { freq: 500.0, level_db: -10.0 });
        let ticks = |secs: f32| (secs * 100.0) as usize;
        for _ in 0..ticks(t.hold_s - 0.5) {
            s.tick(0.01);
        }
        assert!(s.slots()[0].is_some());
        for _ in 0..ticks(1.0 + t.first_depth_db / RELEASE_DB_PER_S) {
            s.tick(0.01);
        }
        assert!(s.slots().iter().all(Option::is_none));
        assert_eq!(s.duck_db(), 0.0);
    }

    #[test]
    fn a_released_notch_keeps_its_rest() {
        let mut s = Suppressor::default();
        let t = Tuning::default();
        s.howl(&Howl { freq: 500.0, level_db: -10.0 });
        for _ in 0..6000 {
            s.tick(0.01);
        }
        let slot = s.slots()[0].unwrap();
        assert!((slot.depth_db - t.rest * t.first_depth_db).abs() < 1e-3, "{}", slot.depth_db);
    }

    #[test]
    fn a_howl_that_comes_back_starts_deep_and_is_held_longer() {
        let mut s = gentle();
        let t = Tuning::new(0.0);
        let h = Howl { freq: 800.0, level_db: -10.0 };
        for _ in 0..80 {
            s.howl(&h);
            s.tick(0.01);
        }
        let first = s.slots()[0].unwrap();
        for _ in 0..1500 {
            s.tick(0.01);
        }
        assert!(s.slots().iter().all(Option::is_none));
        s.howl(&h);
        let again = s.slots().iter().flatten().next().copied().unwrap();
        assert_eq!(again.depth_db, first.max_depth_db);
        assert_eq!(again.hold, 2.0 * t.hold_s);
    }
}
