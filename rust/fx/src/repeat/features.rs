//! What the analysis looks at: per hop of a take its onsets, chords and loudness, and how alike two spans are.

use crate::chord::Chromagram;
use crate::rhythm::Onsets;

pub(crate) const DECIMATE: usize = 4;
pub(crate) const HOP: usize = 128;
const FLUX_FRAME: usize = 512;
const CHROMA_FRAME: usize = 2048;

/// The take's attacks at 12 kHz: the absolute value with a fast rise and a slow fall.
pub(crate) fn envelope(take: &[f32]) -> Vec<f32> {
    let mut e = 0.0f32;
    take.chunks(DECIMATE)
        .map(|c| {
            let x = c.iter().map(|s| s.abs()).fold(0.0, f32::max);
            e = if x > e { x } else { e * 0.995 };
            e
        })
        .collect()
}

pub(crate) struct Features {
    pub(crate) flux: Vec<f32>,
    pub(crate) chroma: Vec<[f32; 12]>,
    pub(crate) energy: Vec<f32>,
    /// Smoothed absolute value at 12 kHz, for the fine alignment.
    pub(crate) envelope: Vec<f32>,
    /// Samples of the take per hop.
    pub(crate) hop: f32,
    /// Hops per minute.
    pub(crate) hops_per_min: f32,
}

pub(crate) fn features(take: &[f32], rate: f32) -> Features {
    // Half a frame of silence either side, so the first and last strums sit in the middle of a frame.
    let pad = vec![0.0f32; CHROMA_FRAME / 2];
    let low: Vec<f32> = pad
        .iter()
        .copied()
        .chain(take.chunks(DECIMATE).map(|c| c.iter().sum::<f32>() / c.len() as f32))
        .chain(pad.iter().copied())
        .collect();
    let mut onsets = Onsets::new(FLUX_FRAME);
    let mut chromagram = Chromagram::new(rate / DECIMATE as f32, CHROMA_FRAME);
    let hops = low.len().saturating_sub(CHROMA_FRAME) / HOP;
    let mut flux = Vec::with_capacity(hops);
    let mut chroma = Vec::with_capacity(hops);
    let mut energy = Vec::with_capacity(hops);
    let mut bass = [0.0; 12];
    for h in 0..hops {
        let at = h * HOP;
        // The flux frame is centred in the chroma frame, so both describe the same moment.
        let mid = at + (CHROMA_FRAME - FLUX_FRAME) / 2;
        let (f, _) = onsets.push(&low[mid..mid + FLUX_FRAME]);
        flux.push(f);
        let mut c = [0.0; 12];
        chromagram.compute(&low[at..at + CHROMA_FRAME], &mut c, &mut bass);
        let norm = c.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            c.iter_mut().for_each(|x| *x /= norm);
        }
        chroma.push(c);
        energy.push((low[mid..mid + FLUX_FRAME].iter().map(|s| s * s).sum::<f32>() / FLUX_FRAME as f32).sqrt());
    }
    Features {
        flux,
        chroma,
        energy,
        envelope: envelope(take),
        hop: (HOP * DECIMATE) as f32,
        hops_per_min: 60.0 * rate / (HOP * DECIMATE) as f32,
    }
}

/// Sample of the take at the centre of hop `h`.
pub(crate) fn sample_of(h: f32) -> f32 {
    h * (HOP * DECIMATE) as f32
}

/// Normalized correlation of `x` with itself `lag` later, over `[from, to)`.
pub(crate) fn autocorr(x: &[f32], lag: usize, from: usize, to: usize) -> f32 {
    let to = to.min(x.len().saturating_sub(lag));
    if to <= from {
        return 0.0;
    }
    let (mut xy, mut xx, mut yy) = (0.0f32, 0.0f32, 0.0f32);
    for t in from..to {
        let (a, b) = (x[t], x[t + lag]);
        xy += a * b;
        xx += a * a;
        yy += b * b;
    }
    if xx <= 0.0 || yy <= 0.0 { 0.0 } else { xy / (xx * yy).sqrt() }
}

/// How well what was played `lag` hops apart matches: chroma (which chords) and flux (which rhythm), 0-1.
pub(crate) fn match_at(f: &Features, lag: usize, from: usize, to: usize) -> f32 {
    let rhythm = autocorr(&f.flux, lag, from, to).max(0.0);
    0.5 * chords_at(f, lag, from, to) + 0.5 * rhythm
}

/// How well the chords `lag` hops apart match, weighted by how loud both are, 0-1.
pub(crate) fn chords_at(f: &Features, lag: usize, from: usize, to: usize) -> f32 {
    let to = to.min(f.chroma.len().saturating_sub(lag));
    if to <= from {
        return 0.0;
    }
    let (mut sim, mut weight) = (0.0f32, 0.0f32);
    for t in from..to {
        let w = f.energy[t].min(f.energy[t + lag]);
        let c: f32 = f.chroma[t].iter().zip(&f.chroma[t + lag]).map(|(a, b)| a * b).sum();
        sim += w * c;
        weight += w;
    }
    if weight > 0.0 { sim / weight } else { 0.0 }
}
