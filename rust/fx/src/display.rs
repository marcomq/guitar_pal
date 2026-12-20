//! What the UI shows of a signal (the microphone, the output): a log-spaced spectrum, a triggered waveform and
//! the loudness. Runs on the UI thread, fed from a copy of the audio.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

const FFT_LEN: usize = 2048;
const HISTORY: usize = 2048;
const F_LO: f32 = 40.0;
const F_HI: f32 = 16_000.0;
const DB_FLOOR: f32 = -66.0;
const DB_CEIL: f32 = -6.0;
/// Samples the waveform spans (about 10 ms at 48 kHz).
const WAVE_SPAN: usize = 512;

pub struct Display {
    sample_rate: f32,
    /// The last `HISTORY` samples, oldest first.
    history: Vec<f32>,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    frame: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl Display {
    pub fn new(sample_rate: f32) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_LEN);
        Self {
            sample_rate,
            history: vec![0.0; HISTORY],
            window: (0..FFT_LEN)
                .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT_LEN as f32).cos())
                .collect(),
            frame: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
        }
    }

    /// Appends output samples; only the last `HISTORY` are kept.
    pub fn push(&mut self, samples: &[f32]) {
        let n = samples.len().min(HISTORY);
        self.history.copy_within(n.., 0);
        self.history[HISTORY - n..].copy_from_slice(&samples[samples.len() - n..]);
    }

    /// Fills `spectrum` (40 Hz .. 16 kHz, log-spaced) with levels in 0..1 and `wave` with the waveform in -1..1;
    /// returns the RMS of the last `WAVE_SPAN` samples.
    pub fn analyze(&mut self, spectrum: &mut [f32], wave: &mut [f32]) -> f32 {
        self.bands(spectrum);
        triggered_wave(&self.history, wave);
        self.rms()
    }

    /// The RMS of the last `WAVE_SPAN` samples.
    pub fn rms(&self) -> f32 {
        let tail = &self.history[HISTORY - WAVE_SPAN..];
        (tail.iter().map(|x| x * x).sum::<f32>() / WAVE_SPAN as f32).sqrt()
    }

    fn bands(&mut self, out: &mut [f32]) {
        let tail = &self.history[HISTORY - FFT_LEN..];
        for ((f, &s), &w) in self.frame.iter_mut().zip(tail).zip(&self.window) {
            *f = s * w;
        }
        if self.fft.process_with_scratch(&mut self.frame, &mut self.spectrum, &mut self.scratch).is_err() {
            out.fill(0.0);
            return;
        }
        // The Hann window sums to N/2: a full-scale sine peaks at 0 dB.
        let norm = 4.0 / FFT_LEN as f32;
        let bin_hz = self.sample_rate / FFT_LEN as f32;
        let last = FFT_LEN / 2 - 1;
        let mag = |b: usize| self.spectrum[b].norm();
        let n = out.len();
        for (k, o) in out.iter_mut().enumerate() {
            let b0 = F_LO * (F_HI / F_LO).powf(k as f32 / n as f32) / bin_hz;
            let b1 = F_LO * (F_HI / F_LO).powf((k + 1) as f32 / n as f32) / bin_hz;
            // Bands narrower than a bin interpolate at their centre, else neighbours would share a bin (steps).
            let peak = if b1 - b0 < 1.0 {
                let x = (0.5 * (b0 + b1)).clamp(1.0, (last - 1) as f32);
                let (i, fr) = (x as usize, x.fract());
                mag(i) * (1.0 - fr) + mag(i + 1) * fr
            } else {
                let lo = (b0.ceil() as usize).clamp(1, last);
                (lo..=(b1.floor() as usize).clamp(lo, last)).map(mag).fold(0.0, f32::max)
            } * norm;
            let db = 20.0 * peak.max(1e-9).log10();
            *o = ((db - DB_FLOOR) / (DB_CEIL - DB_FLOOR)).clamp(0.0, 1.0);
        }
    }
}

/// Starts the waveform at a rising zero crossing, so periodic sounds stand still.
fn triggered_wave(history: &[f32], out: &mut [f32]) {
    let latest = history.len() - WAVE_SPAN;
    let start = (latest.saturating_sub(WAVE_SPAN)..latest)
        .rev()
        .find(|&i| history[i] <= 0.0 && history[i + 1] > 0.0)
        .unwrap_or(latest);
    let n = out.len();
    for (j, o) in out.iter_mut().enumerate() {
        *o = history[start + j * WAVE_SPAN / n].clamp(-1.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, amp: f32) -> Vec<f32> {
        (0..HISTORY).map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin()).collect()
    }

    #[test]
    fn a_sine_peaks_in_its_band() {
        let mut d = Display::new(48_000.0);
        d.push(&sine(1000.0, 0.5));
        let (mut spectrum, mut wave) = ([0.0; 64], [0.0; 128]);
        let rms = d.analyze(&mut spectrum, &mut wave);
        let peak = (0..64).max_by(|&x, &y| spectrum[x].total_cmp(&spectrum[y])).unwrap();
        let band = (64.0 * (1000.0f32 / F_LO).ln() / (F_HI / F_LO).ln()) as usize;
        assert!(peak.abs_diff(band) <= 1, "peak {peak}, expected {band}");
        assert!(spectrum[peak] > 0.85, "level {}", spectrum[peak]);
        assert!(spectrum[5] < 0.2 && spectrum[60] < 0.2);
        assert!((rms - 0.5 / 2f32.sqrt()).abs() < 0.01, "rms {rms}");
    }

    #[test]
    fn the_wave_starts_at_a_rising_zero_crossing() {
        let mut d = Display::new(48_000.0);
        d.push(&sine(220.0, 0.8));
        let (mut spectrum, mut wave) = ([0.0; 64], [0.0; 128]);
        d.analyze(&mut spectrum, &mut wave);
        assert!(wave[0].abs() < 0.05 && wave[1] > wave[0], "starts at {} {}", wave[0], wave[1]);
    }

    #[test]
    fn push_keeps_the_newest_samples() {
        let mut d = Display::new(48_000.0);
        d.push(&[1.0; 10]);
        d.push(&vec![2.0; HISTORY + 5]);
        d.push(&[3.0; 4]);
        assert_eq!(d.history[HISTORY - 5], 2.0);
        assert_eq!(&d.history[HISTORY - 4..], &[3.0; 4]);
    }
}
