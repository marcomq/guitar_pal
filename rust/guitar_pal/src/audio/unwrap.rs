//! Undoes an overflow in the phone's microphone path. A knock on the case can drive one channel past full scale,
//! and there the value wraps from +1 to -1 instead of clipping: a crackle at full level. Measured on a Pixel.

/// How long a channel may stay past full scale; longer means a step was misread, and the count starts anew.
const LONGEST_S: f32 = 0.05;

/// One channel's overflow count.
#[derive(Clone, Copy, Default)]
pub struct Unwrap {
    last: f32,
    offset: f32,
    over: u32,
}

impl Unwrap {
    /// The sample as it should have been: continued past full scale, then clipped.
    pub fn next(&mut self, x: f32, rate: f32) -> f32 {
        self.offset -= 2.0 * ((x - self.last) / 2.0).round();
        self.last = x;
        self.over = if self.offset == 0.0 { 0 } else { self.over + 1 };
        if self.over as f32 > LONGEST_S * rate {
            (self.offset, self.over) = (0.0, 0);
        }
        (x + self.offset).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn wrap(x: f32) -> f32 {
        x - 2.0 * (x / 2.0).round()
    }

    #[test]
    fn a_wrapped_knock_comes_out_clipped() {
        let mut u = Unwrap::default();
        for i in 0..4800 {
            let x = 3.5 * (i as f32 / RATE * 200.0 * std::f32::consts::TAU).sin();
            assert!((u.next(wrap(x), RATE) - x.clamp(-1.0, 1.0)).abs() < 1e-4, "at {i}");
        }
    }

    #[test]
    fn a_normal_signal_is_untouched() {
        let mut u = Unwrap::default();
        for i in 0..4800 {
            let x = 0.99 * (i as f32 / RATE * 3000.0 * std::f32::consts::TAU).sin();
            assert_eq!(u.next(x, RATE), x);
        }
    }

    #[test]
    fn a_misread_step_does_not_mute_the_microphone() {
        let mut u = Unwrap::default();
        u.next(-0.9, RATE);
        u.next(0.9, RATE);
        let out = (0..4800).map(|_| u.next(0.1, RATE)).last();
        assert_eq!(out, Some(0.1));
    }
}
