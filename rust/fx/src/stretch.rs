//! Another tempo at the same pitch (WSOLA): a loop is cut into short grains, which go on from each other as long as
//! they are near their place in the new tempo, and else jump to the spot near it that fits on best.
//!
//! ```text
//! loop   ├──1──┤▒├──2──┤▒├──3──┤ + seam        ▒ left out (faster) or played twice (slower)
//! out    ├──1──┼──2──┼──3──┤ + seam            each joint a crossfade of `JOIN_S`
//! ```

const GRAIN_S: f64 = 0.05;
/// Longer than a cycle of the low E, so that the joint is found by the lowest string too.
const JOIN_S: f64 = 0.015;
/// A grain may lie this far from its place: half a cycle of the low E at least.
const OFF_S: f64 = 0.007;
/// The search looks at every so many frames first.
const COARSE: usize = 4;

/// `loop_frames` of interleaved stereo as `frames`, at the pitch it has. What follows the loop in `stereo`, its seam,
/// follows it in the result too, `seam` frames of it.
pub fn stretch(stereo: &[f32], loop_frames: usize, frames: usize, seam: usize, rate: f32) -> Vec<f32> {
    let there = stereo.len() / 2;
    let n = |s: f64| ((s * rate as f64) as usize).max(1);
    let (join, off) = (n(JOIN_S), n(OFF_S));
    let fine = stereo.as_chunks::<2>().0;
    let mean = |c: &[[f32; 2]]| [0, 1].map(|ch| c.iter().map(|f| f[ch]).sum::<f32>() / COARSE as f32);
    let fit = Fit { coarse: fine.chunks(COARSE).map(mean).collect(), fine, join };
    let grains = (frames as f64 / n(GRAIN_S) as f64).round().max(1.0) as usize;
    let begin = |k: usize| k * frames / grains;
    let ratio = loop_frames as f64 / frames.max(1) as f64;

    let mut out = vec![0.0; 2 * (frames + seam)];
    // Where the loop's frame 0 would lie for the grain that plays, as (frame of the loop) - (frame of `out`).
    let mut shift = 0isize;
    for k in 0..grains {
        let (from, to) = (begin(k), if k + 1 == grains { frames + seam } else { begin(k + 1) });
        let old = shift;
        if k > 0 {
            let going_on = from as isize + shift;
            shift = if k + 1 == grains {
                // The last one runs into the seam as the loop does.
                loop_frames as isize - frames as isize
            } else {
                let half = (to - from) as f64 / 2.0;
                let place = ((from as f64 + half) * ratio - half).max(0.0) as isize;
                let last = there.saturating_sub(join) as isize;
                let near = |at: isize| at.clamp(0, last) as usize;
                if (going_on - place).unsigned_abs() <= off {
                    going_on - from as isize
                } else {
                    let (lo, hi) = (near(place - off as isize), near(place + off as isize));
                    fit.best(near(going_on), lo, hi) as isize - from as isize
                }
            };
        }
        let at = |i: usize, shift: isize, ch: usize| {
            let f = usize::try_from(i as isize + shift).unwrap_or(0);
            stereo.get(2 * f + ch).copied().unwrap_or(0.0)
        };
        for i in from..to {
            let x = if old == shift { 1.0 } else { ((i - from) as f32 / join as f32).min(1.0) };
            for ch in 0..2 {
                out[2 * i + ch] = at(i, shift, ch) * x + if x < 1.0 { at(i, old, ch) * (1.0 - x) } else { 0.0 };
            }
        }
    }
    out
}

/// Both channels are compared: their sum is silent where they are opposite.
struct Fit<'a> {
    fine: &'a [[f32; 2]],
    /// `fine`, averaged over every `COARSE` frames.
    coarse: Vec<[f32; 2]>,
    join: usize,
}

impl Fit<'_> {
    /// The frame of `lo..=hi` from which the audio is most like that from `going_on` on.
    fn best(&self, going_on: usize, lo: usize, hi: usize) -> usize {
        let c = COARSE;
        let rough = c * most_alike(&self.coarse, going_on / c, lo / c, hi / c, self.join / c);
        let rough = (rough + going_on % c).clamp(lo, hi);
        most_alike(self.fine, going_on, rough.saturating_sub(c).max(lo), (rough + c).min(hi), self.join)
    }
}

fn most_alike(v: &[[f32; 2]], like: usize, lo: usize, hi: usize, n: usize) -> usize {
    let part = |at: usize| &v[at.min(v.len())..(at + n).min(v.len())];
    let wanted = part(like);
    let score = |at: usize| {
        let (dot, power) = wanted
            .iter()
            .zip(part(at))
            .fold((0.0, 1e-9), |(d, p), (a, b)| (d + a[0] * b[0] + a[1] * b[1], p + b[0] * b[0] + b[1] * b[1]));
        dot / power.sqrt()
    };
    let mut best = (f32::MIN, lo);
    for at in lo..=hi {
        let s = score(at);
        if s > best.0 {
            best = (s, at);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    const RATE: f32 = 48_000.0;
    const SEAM: usize = 240;

    fn stereo(frames: usize, f: impl Fn(usize) -> f32) -> Vec<f32> {
        (0..frames).flat_map(|i| [f(i), -f(i)]).collect()
    }

    fn left(v: &[f32]) -> Vec<f32> {
        v.iter().step_by(2).copied().collect()
    }

    #[test]
    fn the_same_tempo_changes_nothing() {
        let x = stereo(48_000 + SEAM, |i| (i as f32 * 0.37).sin() * 0.3);
        assert_eq!(stretch(&x, 48_000, 48_000, SEAM, RATE), x);
    }

    /// A pure tone is predicted from its last two samples; what is left over is a click.
    #[test]
    fn a_tone_keeps_its_pitch_and_has_no_clicks() {
        for hz in [82.4, 110.0, 329.6] {
            let w = TAU * hz / RATE;
            // Whole cycles, as a loop that fits.
            let cycles = (2.0 * hz).round();
            let frames = (cycles * RATE / hz) as usize;
            let x = stereo(frames + SEAM, |i| 0.5 * (w * i as f32).sin());
            for tempo in [0.7, 0.93, 1.07, 1.25, 1.6] {
                let want = (frames as f32 / tempo) as usize;
                let v = stretch(&x, frames, want, SEAM, RATE);
                assert_eq!(v.len(), 2 * (want + SEAM));
                let v = left(&v);
                let jump = v.windows(3).map(|s| (s[2] - 2.0 * w.cos() * s[1] + s[0]).abs()).fold(0.0, f32::max);
                assert!(jump < 0.004, "{hz} Hz at {tempo}: {jump}");
                let crossings = v[..want].windows(2).filter(|s| s[0] < 0.0 && s[1] >= 0.0).count() as f32;
                let heard = crossings * RATE / want as f32;
                assert!((heard / hz - 1.0).abs() < 0.02, "{hz} Hz at {tempo}: {heard}");
            }
        }
    }

    #[test]
    fn beats_land_on_the_beats_of_the_new_tempo() {
        let beat = 28_800; // 100 BPM
        let pluck = |i: usize| {
            let t = (i % beat) as f32 / RATE;
            0.6 * (-12.0 * t).exp() * (TAU * 196.0 * t).sin()
        };
        let x = stereo(8 * beat + SEAM, pluck);
        for bpm in [80.0, 110.0, 130.0] {
            let new = (60.0 * RATE / bpm) as usize;
            let v = left(&stretch(&x, 8 * beat, 8 * new, SEAM, RATE));
            for k in 1..8 {
                let near = k * new - new / 4..k * new + new / 4;
                let loud = |i: usize| v[i..i + 480].iter().map(|s| s * s).sum::<f32>();
                let rise = near
                    .step_by(48)
                    .max_by(|&a, &b| (loud(a) / (loud(a - 480) + 0.1)).total_cmp(&(loud(b) / (loud(b - 480) + 0.1))));
                let ms = (rise.unwrap() as f32 - (k * new) as f32) * 1000.0 / RATE;
                assert!(ms.abs() < 20.0, "beat {k} at {bpm} BPM: {ms} ms");
            }
        }
    }

    #[test]
    fn it_ends_as_the_loop_does() {
        let x = stereo(48_000 + SEAM, |i| i as f32);
        let v = stretch(&x, 48_000, 40_000, SEAM, RATE);
        assert_eq!(v[0], 0.0);
        assert_eq!(v[2 * 40_000..], x[2 * 48_000..], "the seam");
    }
}
