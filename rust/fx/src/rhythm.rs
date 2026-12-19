//! Rhythm: note onsets from the spectral flux (how much louder the spectrum got since the last frame), the
//! tempo from the flux's autocorrelation, and the beat's phase from where the flux lines up with that period.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

/// Log compression of the magnitudes: log(1 + GAMMA·|X|).
const GAMMA: f32 = 100.0;
/// Frames the adaptive threshold looks back on.
const RECENT: usize = 16;
/// An onset's flux is this many times the recent mean, and above `FLUX_FLOOR`.
const RATIO: f32 = 2.0;
const FLUX_FLOOR: f32 = 0.02;
/// Hops between two onsets, at least.
const MIN_GAP: usize = 3;

pub struct Onsets {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    frame: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    prev: Vec<f32>,
    recent: [f32; RECENT],
    pos: usize,
    /// The flux of the two frames before, the older first.
    before: [f32; 2],
    since: usize,
}

impl Onsets {
    pub fn new(len: usize) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(len);
        Self {
            window: (0..len).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / len as f32).cos()).collect(),
            frame: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            prev: vec![0.0; len / 2 + 1],
            recent: [0.0; RECENT],
            pos: 0,
            before: [0.0; 2],
            since: MIN_GAP,
            fft,
        }
    }

    /// The flux of `frame` (`len` samples) against the frame before, and whether that frame before was an onset:
    /// a peak of the flux, which shows only once the flux falls again.
    pub fn push(&mut self, frame: &[f32]) -> (f32, bool) {
        for ((f, &s), &w) in self.frame.iter_mut().zip(frame).zip(&self.window) {
            *f = s * w;
        }
        let flux = if self.fft.process_with_scratch(&mut self.frame, &mut self.spectrum, &mut self.scratch).is_ok() {
            let norm = 4.0 / self.window.len() as f32;
            let mut sum = 0.0;
            for (p, c) in self.prev.iter_mut().zip(&self.spectrum) {
                let now = (1.0 + GAMMA * c.norm() * norm).ln();
                sum += (now - *p).max(0.0);
                *p = now;
            }
            sum / self.prev.len() as f32
        } else {
            0.0
        };

        let [older, peak] = self.before;
        let mean = self.recent.iter().sum::<f32>() / RECENT as f32;
        self.since += 1;
        let onset = peak > older && peak >= flux && peak > mean * RATIO && peak > FLUX_FLOOR && self.since > MIN_GAP;
        if onset {
            self.since = 0;
        }
        self.recent[self.pos] = peak;
        self.pos = (self.pos + 1) % RECENT;
        self.before = [peak, flux];
        (flux, onset)
    }
}

/// Seconds of flux the tempo is estimated from.
const SPAN_S: f32 = 6.0;
/// Estimated anew every this many seconds, once half the span is there.
const UPDATE_S: f32 = 0.5;
const MIN_BPM: f32 = 50.0;
const MAX_BPM: f32 = 220.0;
/// The prior: a log-normal around 120 BPM, one octave wide (Ellis 2007).
const PRIOR_BPM: f32 = 120.0;
const PRIOR_OCTAVES: f32 = 1.0;
/// Autocorrelation at the period over that at lag 0, at least.
const MIN_CONFIDENCE: f32 = 0.1;

pub struct Tempo {
    hop_s: f32,
    /// The flux, a ring of `SPAN_S`.
    env: Vec<f32>,
    /// Hops pushed so far; the latest is `hops - 1`.
    hops: u64,
    /// Beat period in hops.
    period: Option<f32>,
    next_beat: f64,
    last_beat: Option<f64>,
    ordered: Vec<f32>,
}

impl Tempo {
    pub fn new(hop_s: f32) -> Self {
        let len = (SPAN_S / hop_s) as usize;
        Self {
            hop_s,
            env: vec![0.0; len],
            hops: 0,
            period: None,
            next_beat: 0.0,
            last_beat: None,
            ordered: Vec::with_capacity(len),
        }
    }

    pub fn bpm(&self) -> Option<f32> {
        self.period.map(|p| 60.0 / (p * self.hop_s))
    }

    /// Adds the flux of one hop; returns the tempo when a beat falls on this hop.
    pub fn push(&mut self, flux: f32) -> Option<f32> {
        let len = self.env.len();
        self.env[self.hops as usize % len] = flux;
        self.hops += 1;
        let every = (UPDATE_S / self.hop_s) as u64;
        if self.hops >= len as u64 / 2 && self.hops.is_multiple_of(every) {
            self.estimate();
        }
        let period = self.period?;
        let now = (self.hops - 1) as f64;
        if now < self.next_beat {
            return None;
        }
        self.last_beat = Some(self.next_beat);
        self.next_beat += period as f64;
        self.bpm()
    }

    fn estimate(&mut self) {
        let len = self.env.len();
        let n = (self.hops as usize).min(len);
        self.ordered.clear();
        self.ordered.extend((0..n).map(|i| self.env[(self.hops as usize - n + i) % len]));
        let mean = self.ordered.iter().sum::<f32>() / n as f32;
        self.ordered.iter_mut().for_each(|x| *x = (*x - mean).max(0.0));
        let e = &self.ordered;
        let acf = |lag: usize| e[..n - lag].iter().zip(&e[lag..]).map(|(a, b)| a * b).sum::<f32>();
        let zero = acf(0);
        let lo = (60.0 / (MAX_BPM * self.hop_s)).floor() as usize;
        let hi = ((60.0 / (MIN_BPM * self.hop_s)).ceil() as usize).min(n / 2);
        if zero <= 1e-12 || hi <= lo + 2 {
            self.period = None;
            return;
        }
        let weighted = |lag: usize| {
            let bpm = 60.0 / (lag as f32 * self.hop_s);
            let octaves = (bpm / PRIOR_BPM).log2() / PRIOR_OCTAVES;
            acf(lag) * (-0.5 * octaves * octaves).exp()
        };
        let Some(lag) = (lo + 1..hi).max_by(|&a, &b| weighted(a).total_cmp(&weighted(b))) else { return };
        if acf(lag) / zero < MIN_CONFIDENCE {
            self.period = None;
            return;
        }
        let (a, b, c) = (weighted(lag - 1), weighted(lag), weighted(lag + 1));
        let denom = a - 2.0 * b + c;
        let shift = if denom < 0.0 { (0.5 * (a - c) / denom).clamp(-0.5, 0.5) } else { 0.0 };
        let period = lag as f32 + shift;

        // The phase: the offset back from now at which the flux, read every period, adds up highest.
        let phase_score = |phase: usize| {
            let mut sum = 0.0;
            let mut at = (n - 1) as f32 - phase as f32;
            while at >= 0.0 {
                sum += e[at.round() as usize];
                at -= period;
            }
            sum
        };
        let phase = (0..period.ceil() as usize).max_by(|&a, &b| phase_score(a).total_cmp(&phase_score(b))).unwrap_or(0);
        let now = (self.hops - 1) as f64;
        let mut next = now - phase as f64 + period as f64;
        // A beat just given is not given again because the estimate moved it a little.
        if self.last_beat.is_some_and(|last| next - last < 0.5 * period as f64) {
            next += period as f64;
        }
        self.period = Some(period);
        self.next_beat = next;
    }
}
