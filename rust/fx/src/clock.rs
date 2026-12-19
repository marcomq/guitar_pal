//! The bar grid: tempo and meter turn a sample position into bar, beat and the phase within the beat.
//! Position 0 is the downbeat of bar 0.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarClock {
    pub rate: f32,
    pub bpm: f32,
    pub beats_per_bar: u32,
}

/// Where a sample position falls in the grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub bar: u64,
    /// 0 = the downbeat.
    pub beat: u32,
    /// 0..1 within the beat.
    pub phase: f32,
}

impl BarClock {
    pub const MIN_BPM: f32 = 30.0;
    pub const MAX_BPM: f32 = 300.0;

    /// Tempo and beats per bar are clamped to what can be played: 30-300 BPM, 1-16 beats.
    pub fn new(rate: f32, bpm: f32, beats_per_bar: u32) -> Self {
        let bpm = if bpm.is_finite() { bpm.clamp(Self::MIN_BPM, Self::MAX_BPM) } else { 120.0 };
        Self { rate, bpm, beats_per_bar: beats_per_bar.clamp(1, 16) }
    }

    pub fn samples_per_beat(&self) -> f64 {
        self.rate as f64 * 60.0 / self.bpm as f64
    }

    /// Rounded to whole samples, so that bars line up with buffers exactly.
    pub fn samples_per_bar(&self) -> u64 {
        (self.samples_per_beat() * self.beats_per_bar as f64).round() as u64
    }

    pub fn position(&self, pos: u64) -> Position {
        let bar_len = self.samples_per_bar();
        let in_bar = (pos % bar_len) as f64 / self.samples_per_beat();
        let beat = (in_bar.floor() as u32).min(self.beats_per_bar - 1);
        Position { bar: pos / bar_len, beat, phase: (in_bar - beat as f64).clamp(0.0, 1.0) as f32 }
    }

    /// The first bar line at or after `pos`.
    pub fn next_bar_at(&self, pos: u64) -> u64 {
        pos.div_ceil(self.samples_per_bar()) * self.samples_per_bar()
    }

    /// The sample of beat `n` counted from 0, rounded like the bars: beat 0 of each bar is its bar line.
    pub fn beat_at(&self, n: u64) -> u64 {
        let per_bar = self.beats_per_bar as u64;
        let (bar, beat) = (n / per_bar, n % per_bar);
        bar * self.samples_per_bar() + (beat as f64 * self.samples_per_beat()).round() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_at_120_bpm_in_four_four() {
        let c = BarClock::new(48_000.0, 120.0, 4);
        assert_eq!(c.samples_per_bar(), 96_000);
        assert_eq!(c.position(0), Position { bar: 0, beat: 0, phase: 0.0 });
        assert_eq!(c.position(96_000 + 36_000), Position { bar: 1, beat: 1, phase: 0.5 });
        assert_eq!(c.next_bar_at(1), 96_000);
        assert_eq!(c.next_bar_at(96_000), 96_000);
    }

    #[test]
    fn bars_at_97_bpm_in_three_four_stay_on_whole_samples() {
        let c = BarClock::new(48_000.0, 97.0, 3);
        let bar = c.samples_per_bar();
        assert_eq!(bar, (48_000.0f64 * 60.0 / 97.0 * 3.0).round() as u64);
        for n in 1..1000u64 {
            assert_eq!(c.next_bar_at(n * bar - 1), n * bar);
            assert_eq!(c.position(n * bar).beat, 0);
            assert_eq!(c.beat_at(3 * n), n * bar);
        }
        let p = c.position(bar + bar / 2);
        assert_eq!((p.bar, p.beat), (1, 1));
        assert!((p.phase - 0.5).abs() < 1e-3, "{p:?}");
    }

    #[test]
    fn tempo_and_meter_are_clamped() {
        let c = BarClock::new(48_000.0, 1000.0, 0);
        assert_eq!((c.bpm, c.beats_per_bar), (BarClock::MAX_BPM, 1));
        assert_eq!(BarClock::new(48_000.0, f32::NAN, 4).bpm, 120.0);
    }
}
