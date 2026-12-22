//! Finds the loop in a take: how long the repeating part is, where it starts, how many bars and which tempo.
//!
//! ```text
//!   take (mono) ─÷4─► 12 kHz ─► per hop of 10.7 ms: onset flux, chroma, energy
//!     period   lag with the best match of chroma and flux over the whole take (≥ 2 passes), the shortest of
//!              its multiples that matches as well; refined to the sample on the envelope
//!     bars     the bar count of 1, 2, 4, 8 or 16 whose beat the flux repeats most, with a prior for 80-160 BPM
//!     start    the first strum: players start on the one
//!     cut      pass by pass to the last one before the stop tap: each pass as a whole against the one before
//!              (follows a drifting tempo), then both ends on the attacks of their downbeats (a clean seam)
//! ```
//!
//! Without a repetition the take is one pass (Aeros' auto-quantize): with a steady beat, its length is rounded to
//! whole bars, and when it lies between two, both are offered (`Analysis::choices`); without one, the bar count
//! of 1-16 that puts the tempo into the range wins, at exactly the length played.
//!
//! Runs off the audio thread: it allocates.

pub(crate) mod features;

use features::{DECIMATE, Features, HOP, autocorr, chords_at, envelope, features, match_at, sample_of};

/// The shortest pass: one bar of 4/4 at 160 BPM.
const MIN_PASS_S: f32 = 1.5;
/// The longest pass that is looked for.
const MAX_PASS_S: f32 = 90.0;
/// A multiple of the best lag counts as the period when it matches this well relative to the best.
const MULTIPLE: f32 = 0.9;
/// And its chords match this well relative to those of the best lag.
const CHORDS_MULTIPLE: f32 = 0.95;
/// Match of two passes (0-1) needed to call it a repetition.
const MIN_MATCH: f32 = 0.55;
/// And how well its chords must match (measured: repetitions 0.91 and more, single passes 0.61 and less).
const MIN_CHORDS: f32 = 0.8;
/// Strums softer than this, relative to the loudest flux, are not the first one (noise, touching a string).
const FIRST_STRUM: f32 = 0.15;
/// A length within this many bars of a whole bar count is that bar count.
const SNAP_BARS: f32 = 0.15;
/// How far, in beats, a pass may be from whole bars of the take's beat.
const ON_THE_BEAT: f32 = 0.25;
const BAR_COUNTS: [u32; 7] = [1, 2, 4, 8, 16, 32, 64];
/// A take without a beat has a power of two of bars, up to 2^11: 30 minutes of 2/4 at 137 BPM.
const MAX_LENGTH_LOG2: u32 = 11;
/// How far a pass may lie from where the one before puts it: after the first, whose guess is the mean length,
/// a part of it; later, from the passes before.
const ALIGN_DRIFT: f32 = 0.02;
const ALIGN_REACH_S: f32 = 0.06;
/// Envelope samples per sample of the coarse one the passes are aligned on (1.3 ms).
const COARSE: usize = 16;
/// How long to go on listening after the stop tap before the cut: the attack that ends the pass, and what
/// follows it, must be heard.
pub const POST_ROLL_S: f32 = 0.75;
/// The window around an attack for its exact place.
const ATTACK_BEFORE_S: f32 = 0.02;
const ATTACK_AFTER_S: f32 = 0.04;
/// How far a downbeat may be from the pattern of its pass; other strums lie further apart.
const ATTACK_REACH_S: f32 = 0.06;
/// The start of the window around an attack that shows the noise before it.
const NOISE_S: f32 = 0.0025;
/// The quietest tenth of the take is the noise floor; a strum is this many times louder.
const OVER_NOISE: f32 = 0.5;

/// What the taker may choose from; `bpm` depends on it only for a free length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    /// Loop length in samples at the take's rate.
    pub len: usize,
    pub bars: u32,
    pub bpm: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    /// Sample of the take where the loop starts: the first strum.
    pub start: usize,
    /// The musical end before a long quiet tail, or the stop tap if the end is uncertain.
    pub end: usize,
    /// One choice when sure; two when the length lies between bar counts: the nearer first (pad or truncate).
    pub choices: Vec<Choice>,
    /// Passes played that match each other: 1 without a repetition.
    pub passes: u32,
}

impl Analysis {
    pub fn best(&self) -> Choice {
        self.choices[0]
    }

    /// The pass to cut from `take`: the last one that ends before `end` (the stop tap), so the loop is what was
    /// played most recently and goes on seamlessly from there. Both ends lie on the attacks of the downbeats
    /// played there: `(start, len)` in take samples. `take` should go on for `POST_ROLL_S` after `end`.
    pub fn cut(&self, take: &[f32], rate: f32, choice: &Choice, end: usize) -> (usize, usize) {
        let len = choice.len.max(1);
        let n = end.min(take.len()).saturating_sub(self.start) / len;
        if n <= 1 {
            return (self.start, len);
        }
        let env = envelope(take);
        let low = rate / DECIMATE as f32;
        let samples = |s: f32| (s * low) as usize;
        let first = self.start / DECIMATE;
        // The attack of a downbeat, which a human plays some ms off the pattern of the pass.
        let (before, after) = (samples(ATTACK_BEFORE_S).min(first), samples(ATTACK_AFTER_S));
        let attack = |near: usize| {
            align(&env, first - before, near.saturating_sub(before), before + after, samples(ATTACK_REACH_S))
                .map_or(near, |x| x + before)
        };
        // Pass by pass from downbeat to downbeat: each pass as a whole against the one before, on a coarser
        // envelope, so its strums average out the jitter of each and the steps follow a drifting tempo.
        let coarse: Vec<f32> = env.chunks(COARSE).map(|c| c.iter().copied().fold(0.0, f32::max)).collect();
        let (mut s, mut step) = (first, len / DECIMATE);
        for k in 1..n {
            let reach = if k == 1 { (step as f32 * ALIGN_DRIFT) as usize } else { samples(ALIGN_REACH_S) } / COARSE;
            let (from, guess) = (s / COARSE, step / COARSE);
            let whole = guess.min(coarse.len().saturating_sub(from + guess + reach + 1));
            step = align(&coarse, from, from + guess, whole, reach).map_or(step, |p| (p - from) * COARSE);
            s = attack(s + step);
        }
        let e = attack(s + step);
        (s * DECIMATE, (e - s) * DECIMATE)
    }
}

/// Where `env` around `near` (± `reach`) correlates best with `env` at `like`, over `window` samples.
fn align(env: &[f32], like: usize, near: usize, window: usize, reach: usize) -> Option<usize> {
    if like + window > env.len() || near + reach + window > env.len() || near < reach {
        return None;
    }
    let template = &env[like..like + window];
    let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
    let tm = mean(template);
    (near - reach..=near + reach)
        .map(|at| {
            let other = &env[at..at + window];
            let om = mean(other);
            let (mut xy, mut xx, mut yy) = (0.0f32, 0.0f32, 0.0f32);
            for (a, b) in template.iter().zip(other) {
                let (a, b) = (a - tm, b - om);
                xy += a * b;
                xx += a * a;
                yy += b * b;
            }
            (at, if xx > 0.0 && yy > 0.0 { xy / (xx * yy).sqrt() } else { 0.0 })
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(at, _)| at)
}

/// Settings of the search.
#[derive(Clone, Copy, Debug)]
pub struct Search {
    pub beats_per_bar: u32,
    pub min_bpm: f32,
    pub max_bpm: f32,
    /// Look for repetitions; without, the take is one pass.
    pub repeats: bool,
}

impl Default for Search {
    fn default() -> Self {
        Self { beats_per_bar: 4, min_bpm: 80.0, max_bpm: 160.0, repeats: true }
    }
}

/// The first hop with a strum: its flux is a good part of the loudest, and it stands out of the noise floor.
fn first_strum(f: &Features) -> Option<usize> {
    let loudest = f.flux.iter().copied().fold(0.0, f32::max);
    if loudest <= 0.0 {
        return None;
    }
    let mut sorted = f.energy.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() / 2] * OVER_NOISE;
    // The energy frame covers a strum fully a few hops after its flux.
    (0..f.flux.len()).find(|&h| {
        f.flux[h] >= loudest * FIRST_STRUM && f.energy[h..(h + 6).min(f.energy.len())].iter().any(|&e| e >= floor)
    })
}

/// The peak around `h` of `score`, to a fraction of a hop.
fn parabolic(score: &dyn Fn(usize) -> f32, h: usize) -> f32 {
    if h == 0 {
        return h as f32;
    }
    let (a, b, c) = (score(h - 1), score(h), score(h + 1));
    let denom = a - 2.0 * b + c;
    if denom < -1e-9 { h as f32 + (0.5 * (a - c) / denom).clamp(-0.5, 0.5) } else { h as f32 }
}

/// Refines a period of `len` take samples to the sample, on the envelope, within a hop either way.
fn refine(f: &Features, start: usize, len: f32) -> usize {
    let env = &f.envelope;
    let s = start / DECIMATE;
    let l = (len / DECIMATE as f32).round() as usize;
    if l <= HOP {
        return len.round() as usize;
    }
    let span = HOP;
    let to = env.len().saturating_sub(l + span);
    if to <= s {
        return len.round() as usize;
    }
    let mut best = (l, f32::MIN);
    for lag in l.saturating_sub(span)..=l + span {
        let c = autocorr(env, lag, s, to);
        if c > best.1 {
            best = (lag, c);
        }
    }
    let score = |lag: usize| autocorr(env, lag, s, to);
    let fine = parabolic(&score, best.0);
    (fine * DECIMATE as f32).round() as usize
}

/// The flux's self-similarity at `beat` hops (fractional), for the tempo.
fn beat_strength(f: &Features, beat: f32, from: usize, to: usize) -> f32 {
    let lo = beat.floor() as usize;
    if lo == 0 {
        return 0.0;
    }
    let frac = beat - lo as f32;
    let a = autocorr(&f.flux, lo, from, to);
    let b = autocorr(&f.flux, lo + 1, from, to);
    (a * (1.0 - frac) + b * frac).max(0.0)
}

/// How likely `bpm` is: 1 within the range, halved for each octave outside.
fn prior(bpm: f32, s: &Search) -> f32 {
    if bpm < s.min_bpm {
        0.5f32.powf((s.min_bpm / bpm).log2())
    } else if bpm >= s.max_bpm {
        0.5f32.powf((bpm / s.max_bpm).log2() + 0.01)
    } else {
        1.0
    }
}

/// The bar count for a pass of `pass` hops whose beat the flux repeats most, weighted by the tempo prior.
fn bars_of(f: &Features, pass: f32, s: &Search, from: usize, to: usize) -> (u32, f32) {
    let rate_hops = f.hops_per_min;
    let mut best = (BAR_COUNTS[0], f32::MIN);
    for &n in &BAR_COUNTS {
        let beat = pass / (n * s.beats_per_bar) as f32;
        let bpm = rate_hops / beat;
        let score = (0.2 + beat_strength(f, beat, from, to)) * prior(bpm, s);
        if score > best.1 {
            best = (n, score);
        }
    }
    best
}

/// The steady beat of the take in hops, if there is one: the strongest flux period of 40-200 BPM.
fn beat_of(f: &Features, s: &Search, from: usize, to: usize) -> Option<f32> {
    let rate_hops = f.hops_per_min;
    let (lo, hi) = ((rate_hops / 200.0) as usize, (rate_hops / 40.0) as usize);
    let mut best = (0usize, 0.0f32);
    for lag in lo..=hi {
        let bpm = rate_hops / lag as f32;
        let v = autocorr(&f.flux, lag, from, to).max(0.0) * prior(bpm, s);
        if v > best.1 {
            best = (lag, v);
        }
    }
    (best.1 > 0.3).then(|| {
        let score = |lag: usize| autocorr(&f.flux, lag, from, to);
        parabolic(&score, best.0)
    })
}

/// Of the lags that match nearly as well as the best (`scores` from `lo`), the best one that is whole bars of
/// the take's beat: two passes alone leave other lags almost as alike.
fn on_the_beat(
    f: &Features,
    scores: &[f32],
    lo: usize,
    best: f32,
    s: &Search,
    from: usize,
    to: usize,
) -> Option<usize> {
    let beat = beat_of(f, s, from, to)?;
    let bar = beat * s.beats_per_bar as f32;
    (1..scores.len().saturating_sub(1))
        .filter(|&i| scores[i] >= best * MULTIPLE && scores[i] >= scores[i - 1] && scores[i] >= scores[i + 1])
        .filter(|&i| {
            let bars = (lo + i) as f32 / bar;
            bars >= 0.75 && (bars - bars.round()).abs() * s.beats_per_bar as f32 <= ON_THE_BEAT
        })
        .max_by(|&a, &b| scores[a].total_cmp(&scores[b]))
        .map(|i| lo + i)
}

/// Analyses a take: mono, at `rate`, from the moment recording began; the stop tap was at sample `end`, and
/// the take may go on after it (`POST_ROLL_S`). `None` when nothing was played.
pub fn analyse(take: &[f32], rate: f32, end: usize, s: &Search) -> Option<Analysis> {
    let f = features(take, rate);
    let first = first_strum(&f)?;
    let start = sample_of(first as f32).round().max(0.0) as usize;
    let start = snap_to_attack(take, start, rate);
    let end = end.min(take.len()).max(start);
    if s.repeats
        && let Some(found) = by_repetition(&f, rate, first, start, end, s)
    {
        return Some(found);
    }
    Some(by_beat(&f, first, start, end, s).unwrap_or_else(|| by_length(rate, start, end, s)))
}

/// The loop is what was played more than once: its length is the distance after which the take matches itself.
fn by_repetition(f: &Features, rate: f32, first: usize, start: usize, end: usize, s: &Search) -> Option<Analysis> {
    let hops = f.flux.len();
    let to_hops = |sec: f32| (sec / (f.hop / rate)) as usize;
    let (lo, hi) = (to_hops(MIN_PASS_S), to_hops(MAX_PASS_S).min((hops - first) / 2));
    if hi <= lo {
        return None;
    }
    let scores: Vec<f32> = (lo..=hi).map(|lag| match_at(f, lag, first, hops)).collect();
    let (best_i, best) = scores.iter().enumerate().fold((0, f32::MIN), |m, (i, &v)| if v > m.1 { (i, v) } else { m });
    if best < MIN_MATCH {
        return None;
    }
    let best_lag = on_the_beat(f, &scores, lo, best, s, first, hops).unwrap_or(lo + best_i);
    let lag = single_pass(f, &scores, lo, best, best_lag, first);
    // The rhythm alone repeats every bar, and different chords share notes: a repetition repeats them.
    if chords_at(f, lag, first, hops) < MIN_CHORDS {
        return None;
    }
    let score = |l: usize| if l >= lo && l <= hi { scores[l - lo] } else { 0.0 };
    let pass_hops = parabolic(&score, lag);
    let len = refine(f, start, pass_hops * f.hop);
    let (bars, _) = bars_of(f, len as f32 / f.hop, s, first, hops);
    let bpm = f.hops_per_min / (len as f32 / f.hop / (bars * s.beats_per_bar) as f32);
    let passes = count_passes(f, first, lag, hops);
    Some(Analysis { start, end, choices: vec![Choice { len, bars, bpm }], passes })
}

/// The shortest divisor of `best_lag` that matches nearly as well: one pass, not two. `scores` begin at lag `lo`.
fn single_pass(f: &Features, scores: &[f32], lo: usize, best: f32, best_lag: usize, first: usize) -> usize {
    let hops = f.flux.len();
    let hi = lo + scores.len() - 1;
    for d in (2..=16).rev() {
        let near = (best_lag as f32 / d as f32).round() as usize;
        if near < lo {
            continue;
        }
        let (lag, score) = (near.saturating_sub(2)..=near + 2)
            .filter(|&l| l >= lo && l <= hi)
            .map(|l| (l, scores[l - lo]))
            .fold((near, f32::MIN), |m, x| if x.1 > m.1 { x } else { m });
        // The rhythm repeats every bar anyway: the chords must repeat as well as over the whole lag.
        let chords = chords_at(f, lag, first, hops) >= chords_at(f, best_lag, first, hops) * CHORDS_MULTIPLE;
        if score >= best * MULTIPLE && chords {
            return lag;
        }
    }
    best_lag
}

/// Played once, with a steady beat: whole bars at that tempo, two choices when the end is between bar lines.
fn by_beat(f: &Features, first: usize, start: usize, end: usize, s: &Search) -> Option<Analysis> {
    let hops = f.flux.len();
    let beat = beat_of(f, s, first, hops)?;
    // The rhythm repeats every bar: the bar, over all of them, gives the tempo more precisely than a beat.
    let guess = beat * s.beats_per_bar as f32;
    let flux_at = |lag: usize| autocorr(&f.flux, lag, first, hops);
    let bar = ((guess * 0.9) as usize..=(guess * 1.1) as usize).max_by(|&a, &b| flux_at(a).total_cmp(&flux_at(b)));
    let bar = bar.map_or(guess, |b| parabolic(&flux_at, b));
    let bar_len = refine(f, start, bar * f.hop) as f32;
    let bpm = f.hops_per_min * f.hop * s.beats_per_bar as f32 / bar_len;
    let end = end_of_playing(f, first, start, end, beat, bar_len, s);
    let bars = end.saturating_sub(start) as f32 / bar_len;
    let near = bars.round().max(1.0);
    let choice = |n: f32| Choice { len: (n * bar_len).round() as usize, bars: n as u32, bpm };
    let choices = if (bars - near).abs() <= SNAP_BARS {
        vec![choice(near)]
    } else {
        let (pad, cut) = (bars.ceil(), bars.floor().max(1.0));
        if bars - cut <= pad - bars { vec![choice(cut), choice(pad)] } else { vec![choice(pad), choice(cut)] }
    };
    Some(Analysis { start, end, choices, passes: 1 })
}

/// A final strum normally owns the rest of its beat: `end`, the tap, counts after a short gap, but beats spent
/// reaching for Done don't.
fn end_of_playing(f: &Features, first: usize, start: usize, end: usize, beat: f32, bar_len: f32, s: &Search) -> usize {
    let tap = (end as f32 / f.hop) as usize;
    let energy = &f.energy[first..tap.min(f.flux.len()).max(first)];
    let peak = energy.iter().copied().fold(0.0, f32::max);
    let Some(last) = energy.iter().rposition(|&e| e > peak * 0.02) else { return end };
    let last_sound = sample_of((first + last) as f32);
    if end as f32 - last_sound <= beat * f.hop * 1.25 {
        return end;
    }
    let beats = ((last_sound - start as f32) / (bar_len / s.beats_per_bar as f32)).floor() + 1.0;
    (start + (beats * bar_len / s.beats_per_bar as f32).round() as usize).min(end)
}

/// Neither repeats nor a beat: everything played, as the number of bars with the most likely tempo.
fn by_length(rate: f32, start: usize, end: usize, s: &Search) -> Analysis {
    let len = end.saturating_sub(start);
    let seconds = len as f32 / rate;
    let bpm = |bars: u32| 60.0 * (bars * s.beats_per_bar) as f32 / seconds;
    let bars = (0..=MAX_LENGTH_LOG2)
        .map(|n| 1 << n)
        .max_by(|&a, &b| prior(bpm(a), s).total_cmp(&prior(bpm(b), s)).then(b.cmp(&a)))
        .unwrap_or(1);
    Analysis { start, end, choices: vec![Choice { len, bars, bpm: bpm(bars) }], passes: 1 }
}

/// How many passes of `lag` hops follow each other alike, from `first`.
fn count_passes(f: &Features, first: usize, lag: usize, hops: usize) -> u32 {
    let mut passes = 1;
    let mut at = first;
    while at + 2 * lag <= hops + lag / 4 {
        if match_at(f, lag, at, at + lag) < MIN_MATCH {
            break;
        }
        passes += 1;
        at += lag;
    }
    passes
}

/// Moves `at` back to where the strum's attack begins: the last quiet sample within 30 ms before the peak.
fn snap_to_attack(take: &[f32], at: usize, rate: f32) -> usize {
    let w = (0.03 * rate) as usize;
    let from = at.saturating_sub(w);
    let to = (at + w).min(take.len());
    if to <= from {
        return at;
    }
    let loudest = |x: &[f32]| x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    let peak = loudest(&take[from..to]);
    // Only a window that starts before the strum shows the noise; a take may begin with it.
    let noise = if at >= w { loudest(&take[from..(from + (NOISE_S * rate) as usize).min(to)]) } else { 0.0 };
    let quiet = (peak * 0.1).max(noise * 2.0);
    // The first sample of the window that rises above a tenth of the strum's peak, and above the noise before it.
    take[from..to].iter().position(|s| s.abs() >= quiet).map_or(at, |i| from + i)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn click_track(bpm: f32, beats: usize, accent_every: usize, lead_s: f32) -> Vec<f32> {
        let beat = (60.0 / bpm * SR) as usize;
        let lead = (lead_s * SR) as usize;
        let mut out = vec![0.0; lead + beat * beats + SR as usize];
        for k in 0..beats {
            let f = if k % accent_every == 0 { 660.0 } else { 440.0 };
            for i in 0..2400 {
                out[lead + k * beat + i] +=
                    0.3 * (std::f32::consts::TAU * f * i as f32 / SR).sin() * (1.0 - i as f32 / 2400.0);
            }
        }
        out
    }

    #[test]
    fn silence_has_no_loop() {
        assert_eq!(analyse(&vec![0.0; 5 * SR as usize], SR, 5 * SR as usize, &Search::default()), None);
    }

    #[test]
    fn a_late_done_tap_does_not_add_a_seventeenth_bar() {
        let mut take = click_track(120.0, 64, 4, 0.5);
        let end = (0.5 * SR) as usize + 34 * SR as usize;
        take.resize(end, 0.0);
        let search = Search { repeats: false, ..Search::default() };
        let a = analyse(&take, SR, end, &search).unwrap();
        assert_eq!(a.best().bars, 16, "{a:?}");
    }

    #[test]
    fn a_repeating_pattern_is_cut_at_its_period_from_the_first_click() {
        // A high click every 8 beats: the pattern repeats every 2 bars of 4/4 at 120 BPM (4 s).
        let take = click_track(120.0, 32, 8, 0.5);
        let a = analyse(&take, SR, take.len(), &Search::default()).unwrap();
        let c = a.best();
        assert!((c.len as f32 - 4.0 * SR).abs() < 0.002 * SR, "{a:?}");
        assert!((a.start as f32 - 0.5 * SR).abs() < 0.01 * SR, "{a:?}");
        assert_eq!(c.bars, 2, "{a:?}");
        assert!((c.bpm - 120.0).abs() < 1.0, "{a:?}");
        assert!(a.passes >= 3, "{a:?}");
    }

    /// Three minutes: longer than a tempo guessed from 16 bars could be.
    #[test]
    fn a_long_take_is_cut_like_a_short_one() {
        let take = click_track(120.0, 350, 8, 0.5);
        let a = analyse(&take, SR, take.len(), &Search::default()).unwrap();
        assert_eq!(a.best().bars, 2, "{a:?}");
        let once = Search { repeats: false, ..Search::default() };
        let a = analyse(&take, SR, take.len(), &once).unwrap();
        assert!((87..=88).contains(&a.best().bars) && (a.best().bpm - 120.0).abs() < 1.0, "{a:?}");
        let a = by_length(SR, 0, 180 * SR as usize, &Search::default());
        assert!((80.0..160.0).contains(&a.best().bpm), "{a:?}");
        let a = by_length(SR, 0, 1800 * SR as usize, &Search::default());
        assert!((80.0..160.0).contains(&a.best().bpm), "{a:?}");
    }

    /// The last strum heard exactly on a beat: that beat is played too.
    #[test]
    fn a_final_strum_on_a_beat_owns_it() {
        let (last, beat) = (160, 40.0);
        let hop = sample_of(1.0);
        let mut energy = vec![1.0; last + 1];
        energy.resize(400, 0.0);
        let f = Features {
            flux: vec![0.0; 400],
            chroma: Vec::new(),
            energy,
            envelope: Vec::new(),
            hop,
            hops_per_min: 60.0 * SR / hop,
        };
        let end = end_of_playing(&f, 0, 0, sample_of(399.0) as usize, beat, 4.0 * beat * hop, &Search::default());
        assert_eq!(end, sample_of(last as f32 + beat) as usize);
    }
}
