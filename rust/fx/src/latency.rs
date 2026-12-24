//! How late the microphone hears the output, the whole way round: a few short test tones go out, and where they
//! turn up in what the microphone recorded meanwhile is the latency.

use realfft::RealFftPlanner;

/// The longest latency found.
const MAX_S: f32 = 1.0;
/// When each tone starts. The gaps differ, so an echo later than `MAX_S` never looks like a short one.
const STARTS_S: [f32; 5] = [0.25, 1.4, 2.7, 4.15, 5.75];
const TONE_S: f32 = 0.04;
const TONE_HZ: (f32, f32) = (1_000.0, 6_000.0);
const LEVEL: f32 = 0.5;
/// A tone counts as heard when it stands out this far from the rest of its window, which noise alone never does.
const CLEAR: f32 = 8.0;
/// So many tones must agree, this closely.
const AGREE: usize = 3;
const SPREAD_S: f32 = 0.01;

/// One measurement: made and evaluated on the control side, played and recorded on the audio thread.
pub struct Probe {
    rate: f32,
    out: Box<[f32]>,
    heard: Box<[f32]>,
    at: usize,
}

impl Probe {
    pub fn new(rate: f32) -> Self {
        let frames = ((STARTS_S[STARTS_S.len() - 1] + MAX_S + TONE_S) * rate) as usize + 1;
        let mut out = vec![0.0; frames];
        let tone = tone(rate);
        for start in STARTS_S {
            let start = (start * rate) as usize;
            out[start..start + tone.len()].copy_from_slice(&tone);
        }
        Self { rate, out: out.into(), heard: vec![0.0; frames].into(), at: 0 }
    }

    pub fn seconds(&self) -> f32 {
        self.out.len() as f32 / self.rate
    }

    /// Records `mic` and puts the tones in place of whatever is in `left` and `right`; `true` once it is through.
    pub fn run(&mut self, mic: &[f32], left: &mut [f32], right: &mut [f32]) -> bool {
        left.fill(0.0);
        right.fill(0.0);
        let n = mic.len().min(self.out.len() - self.at);
        let now = self.at..self.at + n;
        left[..n].copy_from_slice(&self.out[now.clone()]);
        right[..n].copy_from_slice(&self.out[now.clone()]);
        self.heard[now].copy_from_slice(&mic[..n]);
        self.at += n;
        self.at == self.out.len()
    }

    /// The latency in ms; `None` when the tones were not heard clearly.
    pub fn latency_ms(&self) -> Option<f32> {
        let tone = tone(self.rate);
        let lags = (MAX_S * self.rate) as usize;
        let mut found: Vec<usize> = STARTS_S
            .iter()
            .filter_map(|start| {
                let start = (start * self.rate) as usize;
                find(&self.heard[start..start + lags + tone.len()], &tone, (SPREAD_S * self.rate) as usize)
            })
            .collect();
        found.sort_unstable();
        let middle = *found.get(found.len() / 2)?;
        found.retain(|lag| lag.abs_diff(middle) as f32 <= SPREAD_S * self.rate);
        (found.len() >= AGREE).then(|| found[found.len() / 2] as f32 / self.rate * 1000.0)
    }
}

/// A sweep, which has one sharp place where it matches itself, unlike a steady tone.
fn tone(rate: f32) -> Vec<f32> {
    let n = (TONE_S * rate) as usize;
    let (lo, hi) = TONE_HZ;
    (0..n)
        .map(|i| {
            let (t, part) = (i as f32 / rate, i as f32 / n as f32);
            let window = 0.5 - 0.5 * (std::f32::consts::TAU * part).cos();
            LEVEL * window * (std::f32::consts::TAU * (lo + 0.5 * (hi - lo) * part) * t).sin()
        })
        .collect()
}

/// Where `tone` begins in `heard`, by cross-correlation; `None` when no place stands out. Samples closer than
/// `near` to the best place don't count as the rest.
fn find(heard: &[f32], tone: &[f32], near: usize) -> Option<usize> {
    let n = heard.len().next_power_of_two();
    let mut planner = RealFftPlanner::<f32>::new();
    let (forward, back) = (planner.plan_fft_forward(n), planner.plan_fft_inverse(n));
    let spectrum = |sound: &[f32]| {
        let mut padded = sound.to_vec();
        padded.resize(n, 0.0);
        let mut out = forward.make_output_vec();
        forward.process(&mut padded, &mut out).ok()?;
        Some(out)
    };
    let mut product = spectrum(heard)?;
    for (h, t) in product.iter_mut().zip(spectrum(tone)?) {
        *h *= t.conj();
    }
    // Both are real up to rounding, which the inverse transform refuses.
    product[0].im = 0.0;
    product[n / 2].im = 0.0;
    let mut match_at = back.make_output_vec();
    back.process(&mut product, &mut match_at).ok()?;
    match_at.truncate(heard.len() - tone.len() + 1);

    let best = (0..match_at.len()).max_by(|&a, &b| match_at[a].abs().total_cmp(&match_at[b].abs()))?;
    let rest = match_at.iter().enumerate().filter(|(i, _)| i.abs_diff(best) > near).map(|(_, m)| m * m);
    let rms = (rest.sum::<f32>() / match_at.len() as f32).sqrt();
    let peak = match_at[best].abs();
    (peak > 0.0 && peak >= CLEAR * rms).then_some(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    /// Runs a probe in a room: `gain` of the output comes back `delay` frames later, on top of `noise`.
    fn measure(rate: f32, delay: impl Fn(usize) -> usize, gain: f32, noise: f32) -> Option<f32> {
        let mut probe = Probe::new(rate);
        let mut played: Vec<f32> = Vec::new();
        let mut seed = 7u32;
        loop {
            let mic: Vec<f32> = (played.len()..played.len() + 480)
                .map(|i| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let hiss = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
                    i.checked_sub(delay(i)).and_then(|i| played.get(i)).unwrap_or(&0.0) * gain + noise * hiss
                })
                .collect();
            let (mut left, mut right) = ([1.0; 480], [1.0; 480]);
            let done = probe.run(&mic, &mut left, &mut right);
            assert_eq!(left, right);
            played.extend(left);
            if done {
                return probe.latency_ms();
            }
        }
    }

    #[test]
    fn finds_every_delay_up_to_a_second_also_quiet_and_in_noise() {
        for rate in [RATE, 44_100.0] {
            for ms in [15.0, 40.0, 250.0, 533.0, 800.0, 990.0] {
                for (gain, noise) in [(0.9, 0.0), (-0.3, 0.01), (0.02, 0.005)] {
                    let got = measure(rate, |_| (ms * rate / 1000.0) as usize, gain, noise);
                    assert!(got.is_some_and(|got| (got - ms).abs() < 0.2), "{ms} ms, {gain}, {noise}: {got:?}");
                }
            }
        }
    }

    #[test]
    fn says_nothing_when_the_tones_are_not_heard() {
        assert_eq!(measure(RATE, |_| 9_600, 0.0, 0.0), None, "silence");
        assert_eq!(measure(RATE, |_| 9_600, 0.0, 0.1), None, "noise");
        assert_eq!(measure(RATE, |_| 9_600, 0.002, 0.1), None, "far too quiet");
        for late in [1.15, 1.3, 1.45, 1.6] {
            assert_eq!(measure(RATE, |_| (late * RATE) as usize, 0.5, 0.0), None, "{late} s is too late");
        }
    }

    #[test]
    fn leaves_out_a_tone_that_went_missing_and_says_nothing_when_the_delay_wanders() {
        let asleep = |i: usize| if (i as f32) < 1.3 * RATE { usize::MAX } else { 9_600 };
        assert!(measure(RATE, asleep, 0.5, 0.001).is_some_and(|ms| (ms - 200.0).abs() < 0.2));
        let wanders = |i: usize| 9_600 + 2_400 * (i as f32 / RATE / 1.3) as usize;
        assert_eq!(measure(RATE, wanders, 0.5, 0.001), None);
    }
}
