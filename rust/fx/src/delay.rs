//! Stereo ping-pong echo: the first repeat on the left, the next on the right, and so on. The feedback path is
//! band-limited (each repeat gets a little darker and thinner, like tape) and softly limited, so a high
//! feedback cannot run away.

use crate::filter::OnePole;
use crate::line::DelayLine;
use crate::params::Smoothed;

const MAX_MS: f32 = 1600.0;
const FEEDBACK_HIGHPASS_HZ: f32 = 150.0;

pub struct Echo {
    sample_rate: f32,
    left: DelayLine,
    right: DelayLine,
    time: Smoothed,
    lowpass: [OnePole; 2],
    highpass: [OnePole; 2],
    tone: f32,
}

impl Echo {
    pub fn new(sample_rate: f32) -> Self {
        let max = (MAX_MS / 1000.0 * sample_rate) as usize;
        let mut highpass = [OnePole::new(), OnePole::new()];
        highpass.iter_mut().for_each(|f| f.set_cutoff(sample_rate, FEEDBACK_HIGHPASS_HZ));
        Self {
            sample_rate,
            left: DelayLine::new(max),
            right: DelayLine::new(max),
            time: Smoothed::new(sample_rate, 150.0, 380.0),
            lowpass: [OnePole::new(), OnePole::new()],
            highpass,
            tone: -1.0,
        }
    }

    /// Once per block: `tone` 0..1 sets how dark the repeats get.
    pub fn set_tone(&mut self, tone: f32) {
        if tone != self.tone {
            self.tone = tone;
            let hz = 1500.0 * 2f32.powf(tone * 3.4);
            self.lowpass.iter_mut().for_each(|f| f.set_cutoff(self.sample_rate, hz));
        }
    }

    /// One mono sample in, the echoes (without the input) out.
    pub fn process(&mut self, x: f32, time_ms: f32, feedback: f32) -> (f32, f32) {
        let delay = self.time.next(time_ms.min(MAX_MS)) * self.sample_rate / 1000.0;
        let yl = self.left.read(delay);
        let yr = self.right.read(delay);
        let back_l = self.highpass[0].highpass(self.lowpass[0].lowpass(yr * feedback));
        let back_r = self.highpass[1].highpass(self.lowpass[1].lowpass(yl * feedback));
        self.left.write(soft_limit(x + back_l));
        self.right.write(soft_limit(back_r));
        (yl, yr)
    }
}

/// Linear up to ±1, then bends towards ±2.
fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 1.0 { x } else { x.signum() * (2.0 - 1.0 / a) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_alternate_left_and_right() {
        let sr = 48_000.0;
        let mut echo = Echo::new(sr);
        echo.set_tone(1.0);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for i in 0..(sr as usize) {
            let (a, b) = echo.process(if i == 0 { 1.0 } else { 0.0 }, 380.0, 0.5);
            l.push(a.abs());
            r.push(b.abs());
        }
        let peak = |v: &[f32]| v.iter().enumerate().fold((0, 0.0f32), |m, (i, &x)| if x > m.1 { (i, x) } else { m });
        let (il, _) = peak(&l[..20_000]);
        let (ir, _) = peak(&r[..40_000]);
        let d = (0.38 * sr) as usize;
        assert!(il.abs_diff(d) < 5, "left repeat at {il}, expected {d}");
        assert!(ir.abs_diff(2 * d) < 10, "right repeat at {ir}, expected {}", 2 * d);
    }

    #[test]
    fn soft_limit_is_continuous_and_bounded() {
        assert_eq!(soft_limit(0.5), 0.5);
        assert!((soft_limit(1.0001) - 1.0).abs() < 1e-3);
        assert!(soft_limit(1e6) < 2.0);
    }
}
