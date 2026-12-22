//! The beat of a song and its bar lines, in hops of the features.

use crate::features::{DECIMATE, Features, autocorr};

const MIN_BPM: f32 = 60.0;
const MAX_BPM: f32 = 200.0;
/// The usual tempo, and how many octaves off it still counts as likely.
const USUAL_BPM: f32 = 100.0;
const OCTAVES: f32 = 0.8;
/// How much a beat that comes early or late costs, against the strength of its onset.
const STEADINESS: f32 = 100.0;
/// Onsets are measured against those this near, so that a quiet verse counts as much as a loud chorus.
const NEARBY_S: f32 = 4.0;
/// Nor are they raised where they vary less than this part of what they do on the whole: noise.
const LEAST_DEVIATION: f32 = 0.1;
/// How many bar lines at clear chord changes a bar with a beat too many or too few must win.
const ODD_BAR: f32 = 2.0;
/// Quieter than this part of the loudest: before the song or after it.
const SILENCE: f32 = 0.02;
/// How far an attack may be from its beat.
const ATTACK_REACH_S: f32 = 0.04;
const ATTACK_WINDOW_S: f32 = 0.015;

/// The beats, in hops; `None` when nothing repeats.
pub(super) fn track(f: &Features) -> Option<Vec<f32>> {
    let onsets = normalized(&f.flux, (NEARBY_S * f.hops_per_min / 60.0) as usize);
    let period = period(&onsets, f.hops_per_min)?;
    let beats = best_path(&onsets, period);
    let loud = SILENCE * f.energy.iter().copied().fold(0.0, f32::max);
    // The mean of a whole beat: a click before the song is no music.
    let sounds = |&b: &usize| {
        let beat = &f.energy[b..(b + period as usize).min(f.energy.len())];
        beat.iter().sum::<f32>() > loud * beat.len() as f32
    };
    let first = beats.iter().position(sounds)?;
    let last = beats.iter().rposition(sounds)?;
    Some(beats[first..=last].iter().map(|&b| b as f32).collect())
}

/// Hops per beat: where the onsets match themselves one, two and four beats later.
fn period(onsets: &[f32], hops_per_min: f32) -> Option<f32> {
    let (lo, hi) = ((hops_per_min / MAX_BPM) as usize, (hops_per_min / MIN_BPM).ceil() as usize);
    if onsets.len() < 8 * hi {
        return None;
    }
    let to = onsets.len();
    let ac: Vec<f32> = (0..=4 * hi + 2).map(|lag| if lag < lo { 0.0 } else { autocorr(onsets, lag, 0, to) }).collect();
    let near = |lag: f32| {
        let l = lag.round() as usize;
        ac[l - 1..=l + 1].iter().copied().fold(0.0, f32::max)
    };
    // In quarter hops: at 200 BPM a whole hop is already 3 % of the tempo.
    (4 * lo..=4 * hi)
        .map(|q| {
            let lag = q as f32 / 4.0;
            let off = (hops_per_min / lag / USUAL_BPM).log2() / OCTAVES;
            (lag, (near(lag) + near(2.0 * lag) + ac[(4.0 * lag).round() as usize]) * (-0.5 * off * off).exp())
        })
        .filter(|&(_, score)| score > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(lag, _)| lag)
}

/// Mean 0, deviation 1 among the `reach` values either side.
fn normalized(x: &[f32], reach: usize) -> Vec<f32> {
    // Sums of the values and of their squares before each place.
    let mut sums = vec![(0.0f64, 0.0f64)];
    for &v in x {
        let (sum, squares) = sums[sums.len() - 1];
        sums.push((sum + v as f64, squares + (v as f64).powi(2)));
    }
    let around = |from: usize, to: usize| {
        let n = (to - from).max(1) as f64;
        let mean = (sums[to].0 - sums[from].0) / n;
        (mean, ((sums[to].1 - sums[from].1) / n - mean * mean).max(0.0).sqrt())
    };
    let least = (LEAST_DEVIATION as f64 * around(0, x.len()).1).max(1e-9);
    let near = |(i, &v): (usize, &f32)| {
        let (mean, deviation) = around(i.saturating_sub(reach), (i + reach).min(x.len()));
        ((v as f64 - mean) / deviation.max(least)) as f32
    };
    x.iter().enumerate().map(near).collect()
}

/// The beats about `period` hops apart that hit the most onsets (Ellis 2007): each hop knows its best beat before.
fn best_path(onsets: &[f32], period: f32) -> Vec<usize> {
    let (near, far) = ((period / 2.0) as usize, (2.0 * period) as usize);
    let mut score = onsets.to_vec();
    let mut before = vec![None; onsets.len()];
    for t in near.max(1)..onsets.len() {
        let best = (t.saturating_sub(far)..=t - near.max(1))
            .map(|b| (b, score[b] - STEADINESS * ((t - b) as f32 / period).ln().powi(2)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((b, s)) = best.filter(|b| b.1 > 0.0) {
            score[t] += s;
            before[t] = Some(b);
        }
    }
    let ending = onsets.len().saturating_sub(far);
    let mut at = (ending..onsets.len()).max_by(|&a, &b| score[a].total_cmp(&score[b]));
    let mut beats = Vec::new();
    while let Some(t) = at {
        beats.push(t);
        at = before[t];
    }
    beats.reverse();
    beats
}

/// The bar lines, the end of the last bar included: every `meter`th beat, where chords change and strums are strong.
/// A player who drops or adds a beat, or a beat tracked twice, makes one odd bar and moves the lines after it.
pub(super) fn downbeats(f: &Features, beats: &[f32], meter: usize) -> Vec<f32> {
    let chords: Vec<[f32; 12]> = beats.windows(2).map(|b| mean_chroma(f, b[0], b[1])).collect();
    let strength = |b: usize| {
        let at = beats[b] as usize;
        f.flux[at.saturating_sub(2)..(at + 3).min(f.flux.len())].iter().copied().fold(0.0, f32::max)
    };
    let loudest = (0..beats.len()).map(strength).sum::<f32>() / beats.len().max(1) as f32;
    let change = |b: usize| match b {
        0 => 0.0,
        b if b < chords.len() => 1.0 - dot(&chords[b - 1], &chords[b]) + 0.2 * strength(b) / loudest.max(1e-9),
        _ => 0.0,
    };
    let usual = (0..beats.len()).map(change).sum::<f32>() / beats.len().max(1) as f32;
    let mut score: Vec<f32> = (0..beats.len()).map(|b| if b == 0 { 0.0 } else { change(b) - usual }).collect();
    let mut before = vec![None; beats.len()];
    for b in meter..beats.len() {
        let odd = |bar: usize| if bar == meter { 0.0 } else { ODD_BAR };
        let best = (meter.saturating_sub(1).max(1)..=meter + 1)
            .filter(|&bar| bar <= b)
            .map(|bar| (b - bar, score[b - bar] - odd(bar)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((line, s)) = best {
            score[b] += s;
            before[b] = Some(line);
        }
    }
    let mut at = (beats.len().saturating_sub(meter)..beats.len()).max_by(|&a, &b| score[a].total_cmp(&score[b]));
    let mut lines = Vec::new();
    while let Some(b) = at {
        lines.push(beats[b]);
        at = before[b];
    }
    lines.reverse();
    // The last bar ends a bar after it began, unless less than half of it was played.
    if let [.., a, b] = lines[..]
        && beats.last().is_some_and(|&end| end - b >= 0.5 * (b - a) - 1.0)
    {
        lines.push(b + (b - a));
    }
    lines
}

/// The average tempo in BPM of the bars between `lines` that have `meter` beats; of all bars when none has.
pub(super) fn tempo(f: &Features, beats: &[f32], lines: &[f32], meter: usize) -> f32 {
    let length = |of: &[&[f32]]| of.iter().map(|bar| bar[1] - bar[0]).sum::<f32>() / of.len() as f32;
    let bars: Vec<&[f32]> = lines.windows(2).collect();
    let regular = |bar: &&[f32]| beats.iter().filter(|&&b| bar[0] <= b && b < bar[1]).count() == meter;
    let even: Vec<&[f32]> = bars.iter().copied().filter(regular).collect();
    f.hops_per_min * meter as f32 / length(if even.is_empty() { &bars } else { &even })
}

/// Chords from hop `from` to `to`, at length 1.
pub(super) fn mean_chroma(f: &Features, from: f32, to: f32) -> [f32; 12] {
    let mut sum = [0.0f32; 12];
    let to = (to as usize).min(f.chroma.len());
    for h in (from as usize).min(to)..to {
        for (s, c) in sum.iter_mut().zip(&f.chroma[h]) {
            *s += c * f.energy[h];
        }
    }
    let norm = dot(&sum, &sum).sqrt().max(1e-9);
    sum.map(|s| s / norm)
}

pub(super) fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// The sample where the attack nearest to sample `near` begins: where `envelope` is loudest after against before,
/// else `near` itself.
pub(super) fn attack(envelope: &[f32], near: f32, rate: f32) -> usize {
    let low = rate / DECIMATE as f32;
    let (at, reach, window) =
        ((near / DECIMATE as f32) as usize, (ATTACK_REACH_S * low) as usize, (ATTACK_WINDOW_S * low) as usize);
    let rise = |i: usize| {
        envelope[i..i + window].iter().sum::<f32>() - envelope[i.saturating_sub(window)..i].iter().sum::<f32>()
    };
    let (from, to) = (at.saturating_sub(reach), (at + reach).min(envelope.len().saturating_sub(window)));
    let steepest = (from..to).max_by(|&a, &b| rise(a).total_cmp(&rise(b))).filter(|&i| rise(i) > 0.0);
    steepest.unwrap_or(at) * DECIMATE
}
