//! When a string is struck, to a few ms: the level of the pick's noise now against just before, sample by sample.
//! Made for the audio thread; `rhythm` hears softer strikes, but only to the hop.

use crate::filter::{Biquad, OnePole};

const NOW_S: f32 = 0.003;
const BEFORE_S: f32 = 0.05;
/// So many times the power just before is a strike, if it is at least `FLOOR` more.
const RATIO: f32 = 2.5;
const FLOOR: f32 = 3e-6;
/// A strum's strings, and the ringing after it, are one strike.
const GAP_S: f32 = 0.1;
/// The pick is heard up here, the strings that still ring hardly.
const PICK_HZ: f32 = 1500.0;
const DEAF_Q: f32 = 1.0;

pub struct Strikes {
    pick: OnePole,
    deaf: [Biquad; 4],
    now: OnePole,
    before: OnePole,
    gap: u32,
    wait: u32,
    loud: bool,
}

impl Strikes {
    /// `deaf_to`: the metronome's two tones in Hz, which a loudspeaker plays into the microphone.
    pub fn new(rate: f32, [a, b]: [f32; 2]) -> Self {
        let pole = |hz| {
            let mut f = OnePole::new();
            f.set_cutoff(rate, hz);
            f
        };
        let slow = |s: f32| pole(1.0 / (std::f32::consts::TAU * s));
        Self {
            pick: pole(PICK_HZ),
            deaf: [a, a, b, b].map(|hz| Biquad::notch(rate, hz, DEAF_Q)),
            now: slow(NOW_S),
            before: slow(BEFORE_S),
            gap: (GAP_S * rate) as u32,
            wait: 0,
            loud: false,
        }
    }

    /// Whether a strike begins with `x`.
    pub fn push(&mut self, x: f32) -> bool {
        let y = self.deaf.iter_mut().fold(self.pick.highpass(x), |y, f| f.process(y));
        let now = self.now.lowpass(y * y);
        let loud = now > RATIO * self.before.lowpass(y * y) + FLOOR;
        let struck = loud && !self.loud && self.wait == 0;
        self.loud = loud;
        self.wait = if struck { self.gap } else { self.wait.saturating_sub(1) };
        struck
    }
}
