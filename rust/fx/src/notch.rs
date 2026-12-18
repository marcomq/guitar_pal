//! The notch filters against acoustic feedback, on the audio thread. Where they sit and how deep they cut is
//! decided by `howl::Suppressor`, through `Params::notches`.

use crate::filter::Biquad;
use crate::params::{NOTCHES, Notch};

/// About 1/14 octave wide: narrow enough not to be heard on a guitar, wide enough for a drifting howl.
pub const Q: f32 = 20.0;

pub struct NotchBank {
    sample_rate: f32,
    filters: [Biquad; NOTCHES],
    /// Frequency and depth each filter was set to; depth 0 = off.
    set_to: [(f32, f32); NOTCHES],
}

impl NotchBank {
    pub fn new(sample_rate: f32) -> Self {
        Self { sample_rate, filters: [Biquad::passthrough(); NOTCHES], set_to: [(0.0, 0.0); NOTCHES] }
    }

    /// Once per block: follows the slots that changed.
    pub fn update(&mut self, notches: &[Notch; NOTCHES]) {
        for (i, n) in notches.iter().enumerate() {
            let now = (n.freq.get(), n.depth_db.get().max(0.0));
            if now == self.set_to[i] {
                continue;
            }
            if now.1 == 0.0 {
                self.filters[i] = Biquad::passthrough();
            } else {
                self.filters[i].set_peaking(self.sample_rate, now.0, Q, -now.1);
            }
            self.set_to[i] = now;
        }
    }

    pub fn process(&mut self, mut x: f32) -> f32 {
        for (f, &(_, depth)) in self.filters.iter_mut().zip(&self.set_to) {
            if depth > 0.0 {
                x = f.process(x);
            }
        }
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::Params;

    fn rms_through(bank: &mut NotchBank, hz: f32, sr: f32) -> f32 {
        let n = sr as usize / 2;
        let out: Vec<f32> = (0..n).map(|i| bank.process((std::f32::consts::TAU * hz * i as f32 / sr).sin())).collect();
        (out[n / 2..].iter().map(|x| x * x).sum::<f32>() / (n / 2) as f32).sqrt()
    }

    #[test]
    fn cuts_at_its_frequency_and_leaves_the_rest() {
        let sr = 48_000.0;
        let params = Params::default();
        params.notches[0].freq.set(1000.0);
        params.notches[0].depth_db.set(18.0);
        let mut bank = NotchBank::new(sr);
        bank.update(&params.notches);
        let at = 20.0 * rms_through(&mut bank, 1000.0, sr).log10() + 3.01;
        let near = 20.0 * rms_through(&mut bank, 1300.0, sr).log10() + 3.01;
        assert!((at + 18.0).abs() < 1.0, "at the notch: {at:.1} dB");
        assert!(near > -1.0, "a third away: {near:.1} dB");
    }
}
