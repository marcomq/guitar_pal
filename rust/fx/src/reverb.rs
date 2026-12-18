//! Room reverb: pre-delay → early reflections (taps scaled by the room size) → four allpasses for a diffuse
//! onset → an 8-line feedback delay network with a Hadamard matrix. Each line has its decay gain from the RT60
//! and a lowpass for the absorption of high frequencies. The lines' lengths drift slowly by a few samples,
//! which smooths the metallic ringing a fixed network has.

use std::f32::consts::{FRAC_1_SQRT_2, TAU};

use crate::filter::OnePole;
use crate::line::DelayLine;
use crate::params::Smoothed;

const N: usize = 8;
/// Line lengths at the largest room, in ms; no two share a factor that would make their echoes coincide.
const LINE_MS: [f32; N] = [31.3, 37.9, 43.7, 51.1, 59.3, 67.9, 77.1, 86.3];
/// Early reflections at the largest room: time in ms, gain left, gain right.
const EARLY: [(f32, f32, f32); 8] = [
    (4.3, 0.80, 0.30),
    (7.9, 0.25, 0.75),
    (11.3, 0.65, 0.20),
    (15.1, 0.20, 0.60),
    (19.7, 0.50, 0.15),
    (23.3, 0.15, 0.45),
    (29.9, 0.35, 0.10),
    (34.1, 0.10, 0.30),
];
const DIFFUSION_MS: [f32; 4] = [1.7, 2.9, 4.3, 6.1];
const DIFFUSION_GAIN: f32 = 0.6;
const MAX_PREDELAY_MS: f32 = 100.0;
/// The smallest room is this fraction of the largest.
const MIN_SCALE: f32 = 0.25;
/// Line length drift, in samples at 48 kHz, and its rates in Hz.
const MOD_DEPTH: f32 = 6.0;
const MOD_HZ: [f32; N] = [0.13, 0.21, 0.29, 0.37, 0.17, 0.25, 0.33, 0.41];
const INPUT_HIGHPASS_HZ: f32 = 120.0;
/// Rows of the Hadamard matrix used to take the output, scaled for unity: left and right are uncorrelated.
const OUT_L: [f32; N] = [1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0];
const OUT_R: [f32; N] = [1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0];
const IN_SIGN: [f32; N] = [1.0, 1.0, 1.0, 1.0, -1.0, -1.0, -1.0, -1.0];
const EARLY_LEVEL: f32 = 0.35;
const LATE_LEVEL: f32 = 0.45;

struct Allpass {
    line: DelayLine,
    delay: f32,
}

impl Allpass {
    fn process(&mut self, x: f32) -> f32 {
        let delayed = self.line.read(self.delay);
        let v = x + DIFFUSION_GAIN * delayed;
        self.line.write(v);
        delayed - DIFFUSION_GAIN * v
    }
}

/// Settings read once per block.
#[derive(Clone, Copy)]
pub struct Settings {
    pub room: f32,
    pub decay_s: f32,
    pub tone: f32,
    pub predelay_ms: f32,
}

pub struct Reverb {
    sample_rate: f32,
    pre: DelayLine,
    diffusion: [Allpass; 4],
    lines: [DelayLine; N],
    damping: [OnePole; N],
    input_highpass: OnePole,
    scale: Smoothed,
    predelay: Smoothed,
    /// Quadrature oscillators for the drift: (cos, sin) and their rotation per sample.
    lfo: [(f32, f32); N],
    lfo_step: [(f32, f32); N],
    mod_depth: f32,
    gains: [f32; N],
    settings: Option<Settings>,
}

impl Reverb {
    pub fn new(sample_rate: f32) -> Self {
        let ms = |ms: f32| ms / 1000.0 * sample_rate;
        let mod_depth = MOD_DEPTH * sample_rate / 48_000.0;
        let early_max = EARLY[EARLY.len() - 1].0;
        let diffusion = DIFFUSION_MS.map(|d| Allpass { line: DelayLine::new(ms(d) as usize + 1), delay: ms(d) });
        let mut input_highpass = OnePole::new();
        input_highpass.set_cutoff(sample_rate, INPUT_HIGHPASS_HZ);
        Self {
            sample_rate,
            pre: DelayLine::new(ms(MAX_PREDELAY_MS + early_max) as usize + 4),
            diffusion,
            lines: LINE_MS.map(|l| DelayLine::new((ms(l) + mod_depth) as usize + 4)),
            damping: std::array::from_fn(|_| OnePole::new()),
            input_highpass,
            scale: Smoothed::new(sample_rate, 300.0, 0.6),
            predelay: Smoothed::new(sample_rate, 100.0, 15.0),
            lfo: std::array::from_fn(|i| ((i as f32).cos(), (i as f32).sin())),
            lfo_step: MOD_HZ.map(|hz| ((TAU * hz / sample_rate).cos(), (TAU * hz / sample_rate).sin())),
            mod_depth,
            gains: [0.0; N],
            settings: None,
        }
    }

    /// Once per block: decay gains and damping follow `s`. The room size and pre-delay glide inside `process`.
    pub fn set(&mut self, s: Settings) {
        if self.settings.is_some_and(|old| {
            old.decay_s == s.decay_s && old.tone == s.tone && old.room == s.room && old.predelay_ms == s.predelay_ms
        }) {
            return;
        }
        self.settings = Some(s);
        let scale = room_scale(s.room);
        for (i, g) in self.gains.iter_mut().enumerate() {
            let seconds = LINE_MS[i] * scale / 1000.0;
            *g = 10f32.powf(-3.0 * seconds / s.decay_s.max(0.1));
        }
        // A dark room absorbs from 1.5 kHz up, a bright one only above 12 kHz.
        let hz = 1500.0 * 2f32.powf(s.tone.clamp(0.0, 1.0) * 3.0);
        self.damping.iter_mut().for_each(|f| f.set_cutoff(self.sample_rate, hz));
    }

    /// One mono sample in, the reverb (without the dry signal) out.
    pub fn process(&mut self, x: f32) -> (f32, f32) {
        let Some(s) = self.settings else { return (0.0, 0.0) };
        let ms = self.sample_rate / 1000.0;
        let scale = self.scale.next(room_scale(s.room));
        let predelay = self.predelay.next(s.predelay_ms.clamp(0.0, MAX_PREDELAY_MS)) * ms;

        self.pre.write(self.input_highpass.highpass(x));
        let (mut early_l, mut early_r) = (0.0, 0.0);
        for &(t, gl, gr) in &EARLY {
            let tap = self.pre.read(predelay + t * scale * ms);
            early_l += tap * gl;
            early_r += tap * gr;
        }
        let mut diffused = self.pre.read(predelay + EARLY[0].0 * scale * ms);
        for ap in &mut self.diffusion {
            diffused = ap.process(diffused);
        }

        let mut v = [0.0; N];
        for i in 0..N {
            let (c, s_) = self.lfo[i];
            let (sc, ss) = self.lfo_step[i];
            self.lfo[i] = (c * sc - s_ * ss, c * ss + s_ * sc);
            let len = LINE_MS[i] * scale * ms + self.mod_depth * (1.0 + s_);
            v[i] = self.lines[i].read(len);
        }
        let (mut late_l, mut late_r) = (0.0, 0.0);
        for i in 0..N {
            late_l += v[i] * OUT_L[i];
            late_r += v[i] * OUT_R[i];
            v[i] = self.damping[i].lowpass(v[i]) * self.gains[i];
        }
        hadamard(&mut v);
        for i in 0..N {
            self.lines[i].write(v[i] + diffused * IN_SIGN[i]);
        }
        // Keep the oscillators on the unit circle despite rounding.
        for (c, s_) in &mut self.lfo {
            let norm = 1.5 - 0.5 * (*c * *c + *s_ * *s_);
            *c *= norm;
            *s_ *= norm;
        }
        let late = LATE_LEVEL / (N as f32).sqrt();
        (early_l * EARLY_LEVEL + late_l * late, early_r * EARLY_LEVEL + late_r * late)
    }
}

fn room_scale(room: f32) -> f32 {
    MIN_SCALE + (1.0 - MIN_SCALE) * room.clamp(0.0, 1.0)
}

/// In-place 8-point Hadamard transform, scaled to stay energy-preserving.
fn hadamard(v: &mut [f32; N]) {
    let mut h = 1;
    while h < N {
        for i in (0..N).step_by(h * 2) {
            for j in i..i + h {
                let (a, b) = (v[j], v[j + h]);
                v[j] = a + b;
                v[j + h] = a - b;
            }
        }
        h *= 2;
    }
    // 1/sqrt(8)
    let k = FRAC_1_SQRT_2 * 0.5;
    v.iter_mut().for_each(|x| *x *= k);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(decay_s: f32) -> Settings {
        Settings { room: 0.6, decay_s, tone: 0.5, predelay_ms: 10.0 }
    }

    fn energy(v: &[(f32, f32)]) -> f32 {
        v.iter().map(|(l, r)| l * l + r * r).sum::<f32>() / v.len() as f32
    }

    #[test]
    fn hadamard_preserves_energy() {
        let mut v = [0.3, -1.0, 0.5, 0.0, 2.0, 0.1, -0.7, 0.9];
        let before: f32 = v.iter().map(|x| x * x).sum();
        hadamard(&mut v);
        let after: f32 = v.iter().map(|x| x * x).sum();
        assert!((before - after).abs() < 1e-4);
    }

    #[test]
    fn impulse_tail_decays_by_about_60_db_per_rt60() {
        let sr = 48_000.0;
        let mut reverb = Reverb::new(sr);
        reverb.set(settings(1.5));
        let out: Vec<_> = (0..(sr as usize * 3)).map(|i| reverb.process(if i == 0 { 1.0 } else { 0.0 })).collect();
        assert!(out.iter().all(|(l, r)| l.is_finite() && r.is_finite()));
        let win = |t: f32| energy(&out[(t * sr) as usize..((t + 0.1) * sr) as usize]);
        let drop_db = 10.0 * (win(0.2) / win(1.7)).log10();
        // High frequencies decay faster than the RT60 through the damping, so a little more than 60 dB.
        assert!((50.0..85.0).contains(&drop_db), "drop over 1.5 s: {drop_db:.1} dB");
        assert!(win(0.2) > 0.0);
    }

    #[test]
    fn left_and_right_differ() {
        let sr = 48_000.0;
        let mut reverb = Reverb::new(sr);
        reverb.set(settings(2.0));
        let out: Vec<_> = (0..24_000).map(|i| reverb.process(if i == 0 { 1.0 } else { 0.0 })).collect();
        let tail = &out[4_800..];
        let corr: f32 = tail.iter().map(|(l, r)| l * r).sum();
        let norm: f32 = tail.iter().map(|(l, r)| l * l + r * r).sum::<f32>() / 2.0;
        assert!((corr / norm).abs() < 0.3, "correlation {}", corr / norm);
    }
}
