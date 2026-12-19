//! The pitch of a single note: YIN (de Cheveigné and Kawahara, 2002), the cumulative mean normalised
//! difference of a frame with itself, shifted by each candidate period.

/// d' below this at a lag: the first such dip is the period (the paper's absolute threshold).
const THRESHOLD: f32 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pitch {
    pub freq: f32,
    /// 1 - d' at the period: near 1 for one clean note, lower for chords and noise.
    pub clarity: f32,
}

pub struct Yin {
    sample_rate: f32,
    tau_min: usize,
    tau_max: usize,
    /// The difference function, and d': it normalised by its mean up to each lag.
    raw: Vec<f32>,
    d: Vec<f32>,
}

impl Yin {
    /// Finds pitches from `f_lo` to `f_hi` Hz.
    pub fn new(sample_rate: f32, f_lo: f32, f_hi: f32) -> Self {
        let tau_min = ((sample_rate / f_hi).floor() as usize).max(2);
        let tau_max = (sample_rate / f_lo).ceil() as usize;
        Self { sample_rate, tau_min, tau_max, raw: vec![0.0; tau_max + 2], d: vec![0.0; tau_max + 2] }
    }

    /// The shortest frame `detect` takes.
    pub fn min_frame(&self) -> usize {
        2 * (self.tau_max + 2)
    }

    /// `None` for silence, a frame shorter than `min_frame` or a period outside the range.
    pub fn detect(&mut self, frame: &[f32]) -> Option<Pitch> {
        if frame.len() < self.min_frame() {
            return None;
        }
        let top = self.tau_max + 1;
        let w = frame.len() - top;
        let d = &mut self.d;
        let mut sum = 0.0;
        d[0] = 1.0;
        for tau in 1..=top {
            let diff: f32 = frame[..w].iter().zip(&frame[tau..tau + w]).map(|(a, b)| (a - b) * (a - b)).sum();
            sum += diff;
            self.raw[tau] = diff;
            d[tau] = if sum > 0.0 { diff * tau as f32 / sum } else { 1.0 };
        }

        let range = self.tau_min..=self.tau_max;
        let tau = match range.clone().find(|&t| d[t] < THRESHOLD) {
            Some(mut t) => {
                while t < self.tau_max && d[t + 1] < d[t] {
                    t += 1;
                }
                t
            }
            None => range.min_by(|&a, &b| d[a].total_cmp(&d[b]))?,
        };
        if tau >= self.tau_max || d[tau] >= 1.0 {
            return None;
        }
        let (a, b, c) = (self.raw[tau - 1], self.raw[tau], self.raw[tau + 1]);
        let denom = a - 2.0 * b + c;
        let shift = if denom > 1e-12 { (0.5 * (a - c) / denom).clamp(-0.5, 0.5) } else { 0.0 };
        Some(Pitch { freq: self.sample_rate / (tau as f32 + shift), clarity: (1.0 - d[tau]).clamp(0.0, 1.0) })
    }
}

/// Amplitude of `freq` in `frame` through a Hann window (Goertzel).
pub fn level_at(frame: &[f32], sample_rate: f32, freq: f32) -> f32 {
    let n = frame.len() as f32;
    let k = 2.0 * (std::f32::consts::TAU * freq / sample_rate).cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for (i, &x) in frame.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n).cos();
        let s = x * w + k * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    4.0 * (s1 * s1 + s2 * s2 - k * s1 * s2).max(0.0).sqrt() / n
}

/// MIDI note number of `freq` (69 = A4 = 440 Hz), with the fraction.
pub fn midi_of(freq: f32) -> f32 {
    69.0 + 12.0 * (freq / 440.0).log2()
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    const SR: f32 = 16_000.0;

    fn tone(freq: f32, harmonics: usize) -> Vec<f32> {
        (0..1024)
            .map(|i| (1..=harmonics).map(|h| (TAU * freq * h as f32 * i as f32 / SR).sin() / h as f32).sum())
            .collect()
    }

    #[test]
    fn finds_the_fundamental_of_a_rich_tone() {
        let mut yin = Yin::new(SR, 70.0, 1500.0);
        for freq in [82.41, 110.0, 196.0, 329.63, 659.26, 1318.5] {
            let p = yin.detect(&tone(freq, 6)).unwrap();
            assert!((midi_of(p.freq) - midi_of(freq)).abs() < 0.1, "{freq} Hz: {p:?}");
            assert!(p.clarity > 0.9, "{freq} Hz: {p:?}");
        }
    }

    #[test]
    fn silence_has_no_pitch() {
        assert_eq!(Yin::new(SR, 70.0, 1500.0).detect(&[0.0; 1024]), None);
    }
}
