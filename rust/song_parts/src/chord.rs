//! Chords from the pitch classes in a frame: the spectrum's peaks folded onto the 12 pitch classes (a
//! chromagram), matched against chord templates by cosine similarity.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

pub const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const F_LO: f32 = 60.0;
const F_HI: f32 = 1000.0;
/// The lowest peak at least `BASS_LEVEL` of the loudest is the bass, which favours the chord whose root it is.
const BASS_LEVEL: f32 = 0.25;
const BASS_BONUS: f32 = 0.1;
/// Peaks this far below the loudest one are left out (-34 dB).
const PEAK_FLOOR: f32 = 0.02;
/// Taken off the score of four-note chords, so a triad wins a tie with the seventh chord it is part of.
const FOUR_NOTE_PENALTY: f32 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Major,
    Minor,
    Seventh,
    Major7,
    Minor7,
    Power,
    Diminished,
    Sus4,
}

impl Quality {
    pub const ALL: [Quality; 8] = [
        Quality::Major,
        Quality::Minor,
        Quality::Seventh,
        Quality::Major7,
        Quality::Minor7,
        Quality::Power,
        Quality::Diminished,
        Quality::Sus4,
    ];

    /// Semitones above the root.
    pub fn intervals(self) -> &'static [usize] {
        match self {
            Quality::Major => &[0, 4, 7],
            Quality::Minor => &[0, 3, 7],
            Quality::Seventh => &[0, 4, 7, 10],
            Quality::Major7 => &[0, 4, 7, 11],
            Quality::Minor7 => &[0, 3, 7, 10],
            Quality::Power => &[0, 7],
            Quality::Diminished => &[0, 3, 6],
            Quality::Sus4 => &[0, 5, 7],
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Quality::Major => "",
            Quality::Minor => "m",
            Quality::Seventh => "7",
            Quality::Major7 => "maj7",
            Quality::Minor7 => "m7",
            Quality::Power => "5",
            Quality::Diminished => "dim",
            Quality::Sus4 => "sus4",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    /// Pitch class, 0 = C.
    pub root: u8,
    pub quality: Quality,
}

impl Chord {
    pub fn name(&self) -> String {
        format!("{}{}", NAMES[self.root as usize % 12], self.quality.suffix())
    }
}

/// MIDI note number of `freq` (69 = A4 = 440 Hz), with the fraction.
pub fn midi_of(freq: f32) -> f32 {
    69.0 + 12.0 * (freq / 440.0).log2()
}

/// "E2" for MIDI note 40.
pub fn note_name(midi: u8) -> String {
    format!("{}{}", NAMES[midi as usize % 12], midi as i32 / 12 - 1)
}

pub struct Chromagram {
    bin_hz: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    frame: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    mag: Vec<f32>,
}

impl Chromagram {
    /// Frames of `len` samples; at 16 kHz, 4096 tell E2 from F2 (5 Hz apart).
    pub fn new(sample_rate: f32, len: usize) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(len);
        Self {
            bin_hz: sample_rate / len as f32,
            window: (0..len).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / len as f32).cos()).collect(),
            frame: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            mag: vec![0.0; len / 2 + 1],
            fft,
        }
    }

    /// Fills `chroma` with the strength of each pitch class, scaled to a maximum of 1, and `bass` with a 1 at the
    /// bass note's pitch class; all zeros in silence. `frame` must have `len` samples.
    pub fn compute(&mut self, frame: &[f32], chroma: &mut [f32; 12], bass: &mut [f32; 12]) {
        chroma.fill(0.0);
        bass.fill(0.0);
        for ((f, &s), &w) in self.frame.iter_mut().zip(frame).zip(&self.window) {
            *f = s * w;
        }
        if self.fft.process_with_scratch(&mut self.frame, &mut self.spectrum, &mut self.scratch).is_err() {
            return;
        }
        for (m, c) in self.mag.iter_mut().zip(&self.spectrum) {
            *m = c.norm();
        }
        let lo = ((F_LO / self.bin_hz) as usize).max(1);
        let hi = ((F_HI / self.bin_hz) as usize).min(self.mag.len() - 2);
        let m = &self.mag;
        let loudest = m[lo..=hi].iter().copied().fold(0.0, f32::max);
        if loudest <= 1e-9 {
            return;
        }
        for b in lo..=hi {
            if m[b] <= m[b - 1] || m[b] < m[b + 1] || m[b] < loudest * PEAK_FLOOR {
                continue;
            }
            let denom = m[b - 1] - 2.0 * m[b] + m[b + 1];
            let shift = if denom < -1e-12 { (0.5 * (m[b - 1] - m[b + 1]) / denom).clamp(-0.5, 0.5) } else { 0.0 };
            let freq = (b as f32 + shift) * self.bin_hz;
            let pc = (midi_of(freq).round() as i32).rem_euclid(12) as usize;
            let strength = m[b] / loudest;
            chroma[pc] += strength;
            if strength >= BASS_LEVEL && bass.iter().all(|&x| x == 0.0) {
                bass[pc] = 1.0;
            }
        }
        let max = chroma.iter().copied().fold(0.0, f32::max);
        if max > 0.0 {
            chroma.iter_mut().for_each(|x| *x /= max);
        }
    }
}

/// What a note puts into the chroma with its first harmonics, each 0.6 of the one before: (semitones above the
/// note, weight). Harmonics 1, 2, 4 fall on the note, 3 and 6 on its fifth, 5 on its major third.
const HARMONICS: [(usize, f32); 6] = [(0, 1.0), (0, 0.6), (7, 0.36), (0, 0.216), (4, 0.13), (7, 0.078)];

/// The chroma a chord's notes give, overtones included, scaled to length 1.
fn template(root: usize, quality: Quality) -> [f32; 12] {
    let mut t = [0.0; 12];
    for &i in quality.intervals() {
        for (h, w) in HARMONICS {
            t[(root + i + h) % 12] += w;
        }
    }
    let norm = t.iter().map(|x| x * x).sum::<f32>().sqrt();
    t.map(|x| x / norm)
}

/// The chord that fits `chroma` best and its score, about 0..1 (cosine similarity with the chroma the chord's
/// notes would give); `None` for an empty chroma.
pub fn best_chord(chroma: &[f32; 12], bass: &[f32; 12]) -> Option<(Chord, f32)> {
    let norm = chroma.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm <= 0.0 {
        return None;
    }
    let mut best: Option<(Chord, f32)> = None;
    for (root, &in_bass) in bass.iter().enumerate() {
        for quality in Quality::ALL {
            let dot: f32 = template(root, quality).iter().zip(chroma).map(|(t, c)| t * c).sum();
            let mut score = dot / norm + BASS_BONUS * in_bass;
            if quality.intervals().len() > 3 {
                score -= FOUR_NOTE_PENALTY;
            }
            if best.is_none_or(|(_, s)| score > s) {
                best = Some((Chord { root: root as u8, quality }, score));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chroma_of(pcs: &[usize]) -> [f32; 12] {
        let mut c = [0.0; 12];
        pcs.iter().for_each(|&p| c[p] = 1.0);
        c
    }

    #[test]
    fn templates_name_their_chords() {
        let cases: [(&[usize], &str); 5] =
            [(&[0, 4, 7], "C"), (&[9, 0, 4], "Am"), (&[7, 11, 2, 5], "G7"), (&[4, 11], "E5"), (&[2, 6, 9], "D")];
        for (pcs, name) in cases {
            let c = chroma_of(pcs);
            let mut bass = [0.0; 12];
            bass[pcs[0]] = 1.0;
            let (chord, score) = best_chord(&c, &bass).unwrap();
            assert_eq!(chord.name(), name, "{pcs:?}");
            assert!(score > 0.95, "{pcs:?}: {score}");
        }
    }

    #[test]
    fn names_of_notes() {
        assert_eq!(note_name(40), "E2");
        assert_eq!(note_name(69), "A4");
        assert_eq!(note_name(61), "C#4");
    }
}
