//! The whole signal path, run by the audio callback in two stages, so that a looper between them records the
//! clean signal and the effects stay adjustable afterwards:
//!
//! ```text
//!      front            (looper)              back
//! mic ─ high-pass ─ L, R ─ + loops ─┬───────────── + ─┬────────────── dry ─┐
//!                                          └─ echo · mix ─┘   └─ reverb ─── wet ──┴─ low, high ─ output gain ─ limiter ─ L, R
//! ```
//!
//! The echo is added to the signal, the reverb is cross-faded with it (equal power: mix 0 is the dry signal
//! unchanged, 0.5 both at -3 dB). With the effects off both mixes are 0. Settings are read once per block of `BLOCK` samples; gains glide per sample.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use crate::delay::Echo;
use crate::filter::Biquad;
use crate::params::{Params, Smoothed, db_to_gain};
use crate::reverb::{Reverb, Settings};

const BLOCK: usize = 32;
/// Takes out handling noise and rumble; the guitar's low E (82 Hz) passes.
const HIGHPASS_HZ: f32 = 60.0;
const LOW_HZ: f32 = 200.0;
const HIGH_HZ: f32 = 3000.0;
const LIMIT: f32 = 0.89;
const LIMITER_RELEASE_MS: f32 = 150.0;

/// One tone control: a shelf for each side, its gain gliding from block to block.
struct Shelf {
    sample_rate: f32,
    hz: f32,
    high: bool,
    gain_db: Smoothed,
    set_db: f32,
    sides: [Biquad; 2],
}

impl Shelf {
    fn new(sample_rate: f32, hz: f32, high: bool) -> Self {
        let gain_db = Smoothed::new(sample_rate / BLOCK as f32, 30.0, 0.0);
        Self { sample_rate, hz, high, gain_db, set_db: 0.0, sides: [Biquad::passthrough(); 2] }
    }

    /// Once per block.
    fn set(&mut self, target_db: f32) {
        if self.set_db == target_db {
            return;
        }
        let glided = self.gain_db.next(target_db);
        self.set_db = if (glided - target_db).abs() < 0.01 { target_db } else { glided };
        self.gain_db.reset(self.set_db);
        self.sides.iter_mut().for_each(|f| f.set_shelf(self.sample_rate, self.hz, self.set_db, self.high));
    }

    fn process(&mut self, (l, r): (f32, f32)) -> (f32, f32) {
        (self.sides[0].process(l), self.sides[1].process(r))
    }
}

pub struct Chain {
    params: Arc<Params>,
    highpass: Biquad,
    echo: Echo,
    reverb: Reverb,
    low: Shelf,
    high: Shelf,
    output_gain: Smoothed,
    echo_mix: Smoothed,
    reverb_mix: Smoothed,
    limiter_gain: f32,
    limiter_release: f32,
}

impl Chain {
    /// Allocates everything it will need; `process` then allocates nothing.
    pub fn new(sample_rate: f32, params: Arc<Params>) -> Self {
        let ms = |ms| Smoothed::new(sample_rate, ms, 0.0);
        Self {
            params,
            highpass: Biquad::highpass(sample_rate, HIGHPASS_HZ, std::f32::consts::FRAC_1_SQRT_2),
            echo: Echo::new(sample_rate),
            reverb: Reverb::new(sample_rate),
            low: Shelf::new(sample_rate, LOW_HZ, false),
            high: Shelf::new(sample_rate, HIGH_HZ, true),
            output_gain: ms(20.0),
            echo_mix: ms(30.0),
            reverb_mix: ms(30.0),
            limiter_gain: 1.0,
            limiter_release: 1.0 - (-1000.0 / (LIMITER_RELEASE_MS * sample_rate)).exp(),
        }
    }

    pub fn params(&self) -> &Arc<Params> {
        &self.params
    }

    /// `input` mono, `left` and `right` as long as it: `front` then `back`.
    pub fn process(&mut self, input: &[f32], left: &mut [f32], right: &mut [f32]) {
        self.front(input, left, right);
        self.back(left, right);
    }

    /// The clean stage: mono `input` into `left` and `right` alike, both as long as it.
    pub fn front(&mut self, input: &[f32], left: &mut [f32], right: &mut [f32]) {
        for ((x, l), r) in input.chunks(BLOCK).zip(left.chunks_mut(BLOCK)).zip(right.chunks_mut(BLOCK)) {
            self.front_block(x, l, r);
        }
    }

    /// The effects stage, in place on `left` and `right` (as long as each other).
    pub fn back(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)) {
            self.back_block(l, r);
        }
    }

    fn front_block(&mut self, input: &[f32], left: &mut [f32], right: &mut [f32]) {
        for ((&x, l), r) in input.iter().zip(left.iter_mut()).zip(right.iter_mut()) {
            let x = self.highpass.process(x);
            (*l, *r) = (x, x);
        }
    }

    fn back_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        let p = &*self.params;
        self.reverb.set(Settings {
            room: p.room.get(),
            decay_s: p.decay_s.get(),
            tone: p.tone.get(),
            wood: p.wood.get(),
        });
        self.low.set(p.low_db.get());
        self.high.set(p.high_db.get());
        let effects = if p.effects.get() > 0.5 { 1.0 } else { 0.0 };
        let output_gain = db_to_gain(p.output_gain_db.get());
        let (echo_mix, echo_ms, feedback) = (p.echo_mix.get() * effects, p.echo_ms.get(), p.echo_feedback.get());
        let reverb_mix = p.reverb_mix.get().clamp(0.0, 1.0) * effects;

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (el, er) = self.echo.process((*l + *r) * 0.5, echo_ms, feedback);
            let mix = self.echo_mix.next(echo_mix);
            let (sl, sr) = (*l + el * mix, *r + er * mix);
            let (wl, wr) = self.reverb.process((sl + sr) * 0.5);
            let m = self.reverb_mix.next(reverb_mix) * FRAC_PI_2;
            let (dry, wet) = (m.cos(), m.sin());
            let gain = self.output_gain.next(output_gain);
            let (ol, or) = self.high.process(self.low.process((sl * dry + wl * wet, sr * dry + wr * wet)));
            (*l, *r) = self.limit(ol * gain, or * gain);
        }
    }

    /// Stereo-linked peak limiter: instant attack, smooth release, a hard clip behind it.
    fn limit(&mut self, l: f32, r: f32) -> (f32, f32) {
        let peak = l.abs().max(r.abs());
        let released = self.limiter_gain + (1.0 - self.limiter_gain) * self.limiter_release;
        let g = if peak > LIMIT { released.min(LIMIT / peak) } else { released };
        self.limiter_gain = g;
        ((l * g).clamp(-1.0, 1.0), (r * g).clamp(-1.0, 1.0))
    }
}
