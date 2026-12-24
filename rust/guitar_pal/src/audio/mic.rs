//! The microphone between its callback and the output's. The two come in blocks of different sizes at uneven times
//! (Bluetooth: 96 frames in, 960 out) and drift apart, so a few samples are kept in reserve. When that runs dry the
//! sound fades out and in again, and when too much piles up the surplus is crossfaded away: neither clicks.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Every fade and crossfade, in frames.
const FADE: usize = 128;
/// Silence at the start, while the output fills its buffers and the microphone settles.
const SETTLE_S: f32 = 0.2;
/// How long the reserve must have been too large before some of it goes.
const WATCH_S: f32 = 1.0;
/// The reserve grows with every gap, up to this many blocks.
const MOST_BLOCKS: usize = 4;

/// How often the microphone was interrupted since the start.
#[derive(Default)]
pub struct Breaks {
    pub gaps: AtomicUsize,
    pub skips: AtomicUsize,
}

pub struct MicBuffer {
    rx: rtrb::Consumer<f32>,
    settle: usize,
    watch: usize,
    open: bool,
    gain: f32,
    last: f32,
    reserve: usize,
    /// The least left over by a callback, and the frames played, since the watch began.
    low: usize,
    watched: usize,
    /// What a skip fades out of; `faded` frames of it are done.
    old: [f32; FADE],
    faded: usize,
}

impl MicBuffer {
    /// `reserve_s`: the reserve to begin with, at least one block.
    pub fn new(rx: rtrb::Consumer<f32>, rate: f32, reserve_s: f32) -> Self {
        Self {
            rx,
            settle: (SETTLE_S * rate) as usize,
            watch: (WATCH_S * rate) as usize,
            open: false,
            gain: 0.0,
            last: 0.0,
            reserve: (reserve_s * rate) as usize,
            low: usize::MAX,
            watched: 0,
            old: [0.0; FADE],
            faded: FADE,
        }
    }

    /// Before an output callback of `frames`; `input_block` is the microphone's largest one so far.
    pub fn begin(&mut self, frames: usize, input_block: usize, breaks: &Breaks) {
        let block = frames.max(input_block);
        let most = (MOST_BLOCKS * block).min(self.rx.buffer().capacity().saturating_sub(frames + input_block));
        self.reserve = self.reserve.max(block).min(most);
        let ready = self.rx.slots();
        if self.settle > 0 {
            self.settle = self.settle.saturating_sub(frames);
            // A full buffer would lose what comes next, and leave a jump behind.
            self.discard(ready.saturating_sub(frames + most));
        } else if !self.open {
            if self.gain == 0.0 && ready >= frames + self.reserve {
                self.discard(ready - frames - self.reserve);
                self.open = true;
                (self.low, self.watched) = (usize::MAX, 0);
            }
        } else if ready < frames {
            self.open = false;
            self.reserve = (self.reserve + block / 2).min(most);
            breaks.gaps.fetch_add(1, Ordering::Relaxed);
        } else {
            self.low = self.low.min(ready - frames);
            self.watched += frames;
            if self.watched >= self.watch {
                let surplus = self.low.saturating_sub(self.reserve);
                if surplus >= input_block.max(FADE) {
                    self.skip(surplus);
                    breaks.skips.fetch_add(1, Ordering::Relaxed);
                }
                (self.low, self.watched) = (usize::MAX, 0);
            }
        }
    }

    pub fn fill(&mut self, out: &mut [f32]) {
        for s in out {
            if self.open || self.gain > 0.0 {
                self.last = self.rx.pop().unwrap_or(self.last);
            }
            if self.faded < FADE {
                let new = (self.faded + 1) as f32 / FADE as f32;
                self.last = self.last * new + self.old[self.faded] * (1.0 - new);
                self.faded += 1;
            }
            let step = if self.open { 1.0 } else { -1.0 } / FADE as f32;
            self.gain = (self.gain + step).clamp(0.0, 1.0);
            *s = self.last * self.gain;
        }
    }

    /// Goes on `frames` later, at least `FADE`.
    fn skip(&mut self, frames: usize) {
        for s in &mut self.old {
            *s = self.rx.pop().unwrap_or(0.0);
        }
        self.faded = 0;
        self.discard(frames - FADE);
    }

    fn discard(&mut self, frames: usize) {
        if let Ok(chunk) = self.rx.read_chunk(frames.min(self.rx.slots())) {
            chunk.commit_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    struct Run {
        out: Vec<f32>,
        breaks: (usize, usize),
        /// Frames in the buffer after each callback of the last second.
        left: Vec<usize>,
    }

    /// Plays a 200 Hz tone through the buffer: blocks of `input` frames in and `output` frames out, each up to
    /// `jitter` frames late, the output `first` blocks at once at the start, the microphone `drift` faster.
    fn run(input: usize, output: usize, first: usize, jitter: f64, drift: f64, seconds: usize) -> Run {
        let (mut tx, rx) = rtrb::RingBuffer::new(16_384);
        let mut mic = MicBuffer::new(rx, RATE, 0.0);
        let breaks = Breaks::default();
        let mut seed = 1u32;
        let mut late = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            jitter * (seed >> 8) as f64 / (1 << 24) as f64
        };
        let (mut out, mut left) = (vec![0.0; seconds * RATE as usize / output * output], Vec::new());
        let (mut fed, mut blocks) = (0usize, 0usize);
        let mut next_in = late();
        for (k, block) in out.chunks_mut(output).enumerate() {
            let at = 2000.0 + (k.saturating_sub(first) * output) as f64 + late();
            while next_in <= at {
                for _ in 0..input {
                    let _ = tx.push(0.5 * (std::f32::consts::TAU * 200.0 * (fed % 240) as f32 / RATE).sin());
                    fed += 1;
                }
                blocks += 1;
                next_in = (blocks * input) as f64 / (1.0 + drift) + late();
            }
            mic.begin(block.len(), input, &breaks);
            mic.fill(block);
            if (k * output) as f32 > (seconds - 1) as f32 * RATE {
                left.push(mic.rx.slots());
            }
        }
        Run { out, breaks: (breaks.gaps.into_inner(), breaks.skips.into_inner()), left }
    }

    fn clicks(out: &[f32]) -> usize {
        out.windows(2).filter(|w| (w[1] - w[0]).abs() > 0.03).count()
    }

    #[test]
    fn uneven_callbacks_do_not_click() {
        for (input, output, first, jitter) in
            [(96, 96, 0, 60.0), (96, 672, 3, 300.0), (96, 960, 4, 500.0), (96, 960, 4, 1500.0), (512, 512, 1, 200.0)]
        {
            let r = run(input, output, first, jitter, 0.0, 60);
            assert_eq!(clicks(&r.out), 0, "{input}/{output}");
            assert!(r.breaks.0 <= 4, "{input}/{output}: {:?}", r.breaks);
            let block = input.max(output);
            assert!(r.left.iter().all(|&l| l <= (MOST_BLOCKS + 1) * block), "{input}/{output}: {:?}", r.left);
        }
    }

    #[test]
    fn drifting_clocks_do_not_click_and_do_not_pile_up() {
        for drift in [-2e-4, 2e-4] {
            let r = run(96, 960, 4, 300.0, drift, 300);
            assert_eq!(clicks(&r.out), 0, "{drift}");
            assert!(r.breaks.0 + r.breaks.1 > 0, "{drift}: the drift needs correcting");
            assert!(r.left.iter().all(|&l| l < 3000), "{drift}: {:?}", r.left);
        }
    }

    /// At 96 kHz more comes in while the microphone settles than the buffer holds.
    #[test]
    fn a_high_sample_rate_does_not_overflow_at_the_start() {
        let rate = 2.0 * RATE;
        let (mut tx, rx) = rtrb::RingBuffer::new(16_384);
        let (mut mic, breaks) = (MicBuffer::new(rx, rate, 0.0), Breaks::default());
        let (mut out, mut lost) = (vec![0.0; 960 * 100], 0);
        for (k, block) in out.chunks_mut(960).enumerate() {
            for i in k * 960..(k + 1) * 960 {
                lost += usize::from(tx.push(0.5 * (i as f32 * 0.013).sin()).is_err());
            }
            mic.begin(960, 960, &breaks);
            mic.fill(block);
        }
        assert_eq!((lost, clicks(&out)), (0, 0));
        assert!(out[40_000..].iter().any(|s| s.abs() > 0.4), "it is heard");
    }

    #[test]
    fn a_reserve_to_begin_with_saves_the_gaps_that_would_find_it() {
        let gaps = |reserve_s| {
            let (mut tx, rx) = rtrb::RingBuffer::new(16_384);
            let (mut mic, breaks) = (MicBuffer::new(rx, RATE, reserve_s), Breaks::default());
            for k in 0..1000 {
                // Every 200th block comes two callbacks late.
                let blocks = match k % 200 {
                    150 | 151 => 0,
                    152 => 3,
                    _ => 1,
                };
                (0..96 * blocks).for_each(|_| tx.push(0.5).unwrap());
                mic.begin(96, 96, &breaks);
                mic.fill(&mut [0.0; 96]);
            }
            breaks.gaps.into_inner()
        };
        assert!(gaps(0.0) > 0);
        assert_eq!(gaps(0.005), 0);
    }

    #[test]
    fn a_steady_microphone_comes_through_unchanged() {
        let r = run(96, 96, 0, 0.0, 0.0, 5);
        assert_eq!(r.breaks, (0, 0));
        let second = &r.out[2 * 48_000..3 * 48_000];
        assert!((second.iter().fold(0.0f32, |a, s| a.max(s.abs())) - 0.5).abs() < 1e-3);
    }
}
