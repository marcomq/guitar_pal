//! A delay line with fractional reads, allocated once.

pub(crate) struct DelayLine {
    buf: Vec<f32>,
    mask: usize,
    /// Where the next sample goes.
    pos: usize,
}

impl DelayLine {
    /// Holds at least `max_delay` samples.
    pub fn new(max_delay: usize) -> Self {
        let len = (max_delay + 2).next_power_of_two();
        Self { buf: vec![0.0; len], mask: len - 1, pos: 0 }
    }

    pub fn write(&mut self, x: f32) {
        self.buf[self.pos] = x;
        self.pos = (self.pos + 1) & self.mask;
    }

    /// The sample written `delay` samples ago (1 = the last one), linearly interpolated.
    pub fn read(&self, delay: f32) -> f32 {
        let d = delay.clamp(1.0, (self.mask - 1) as f32);
        let i = d as usize;
        let frac = d - i as f32;
        let a = self.buf[self.pos.wrapping_sub(i) & self.mask];
        let b = self.buf[self.pos.wrapping_sub(i + 1) & self.mask];
        a + (b - a) * frac
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_what_was_written() {
        let mut line = DelayLine::new(10);
        for i in 0..8 {
            line.write(i as f32);
        }
        assert_eq!(line.read(1.0), 7.0);
        assert_eq!(line.read(3.0), 5.0);
        assert_eq!(line.read(2.5), 5.5);
    }
}
