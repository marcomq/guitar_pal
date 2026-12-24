//! Small filters: one-pole lowpass and a biquad (RBJ cookbook) in transposed direct form II.

use std::f32::consts::TAU;

pub(crate) struct OnePole {
    a: f32,
    y: f32,
}

impl OnePole {
    pub fn new() -> Self {
        Self { a: 1.0, y: 0.0 }
    }

    pub fn set_cutoff(&mut self, sample_rate: f32, hz: f32) {
        self.a = 1.0 - (-TAU * hz / sample_rate).exp();
    }

    pub fn lowpass(&mut self, x: f32) -> f32 {
        self.y += self.a * (x - self.y);
        self.y
    }

    pub fn highpass(&mut self, x: f32) -> f32 {
        x - self.lowpass(x)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    s1: f32,
    s2: f32,
}

impl Biquad {
    pub fn passthrough() -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, s1: 0.0, s2: 0.0 }
    }

    pub fn highpass(sample_rate: f32, hz: f32, q: f32) -> Self {
        let (cos, alpha) = Self::omega(sample_rate, hz, q);
        let a0 = 1.0 + alpha;
        let b = (1.0 + cos) / 2.0;
        Self {
            b0: b / a0,
            b1: -2.0 * b / a0,
            b2: b / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            ..Self::passthrough()
        }
    }

    pub fn notch(sample_rate: f32, hz: f32, q: f32) -> Self {
        let (cos, alpha) = Self::omega(sample_rate, hz, q);
        let a0 = 1.0 + alpha;
        Self {
            b0: 1.0 / a0,
            b1: -2.0 * cos / a0,
            b2: 1.0 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            ..Self::passthrough()
        }
    }

    /// A peaking EQ of `gain_db` at `hz`. Keeps the state, so it can change while running.
    pub fn set_peaking(&mut self, sample_rate: f32, hz: f32, q: f32, gain_db: f32) {
        let (cos, alpha) = Self::omega(sample_rate, hz, q);
        let a = 10f32.powf(gain_db / 40.0);
        let a0 = 1.0 + alpha / a;
        self.b0 = (1.0 + alpha * a) / a0;
        self.b1 = -2.0 * cos / a0;
        self.b2 = (1.0 - alpha * a) / a0;
        self.a1 = -2.0 * cos / a0;
        self.a2 = (1.0 - alpha / a) / a0;
    }

    /// Raises or lowers everything above (`high`) or below `hz` by `gain_db`. Keeps the state, like `set_peaking`.
    pub fn set_shelf(&mut self, sample_rate: f32, hz: f32, gain_db: f32, high: bool) {
        let (cos, alpha) = Self::omega(sample_rate, hz, std::f32::consts::FRAC_1_SQRT_2);
        // The high shelf is the low one mirrored: cos and the odd coefficients change sign.
        let sign = if high { -1.0 } else { 1.0 };
        let cos = cos * sign;
        let a = 10f32.powf(gain_db / 40.0);
        let (up, down, slope) = (a + 1.0, a - 1.0, 2.0 * a.sqrt() * alpha);
        let a0 = up + down * cos + slope;
        self.b0 = a * (up - down * cos + slope) / a0;
        self.b1 = sign * 2.0 * a * (down - up * cos) / a0;
        self.b2 = a * (up - down * cos - slope) / a0;
        self.a1 = sign * -2.0 * (down + up * cos) / a0;
        self.a2 = (up + down * cos - slope) / a0;
    }

    fn omega(sample_rate: f32, hz: f32, q: f32) -> (f32, f32) {
        let w = TAU * hz.clamp(10.0, sample_rate * 0.45) / sample_rate;
        (w.cos(), w.sin() / (2.0 * q))
    }

    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.s1;
        self.s1 = self.b1 * x - self.a1 * y + self.s2;
        self.s2 = self.b2 * x - self.a2 * y;
        y
    }
}
