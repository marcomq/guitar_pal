//! The knobs, shared lock-free between the control side and the audio thread.

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

/// One `f32` behind an atomic.
pub struct Param(AtomicU32);

impl Param {
    pub const fn new(value: f32) -> Self {
        Self(AtomicU32::new(value.to_bits()))
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub fn set(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }
}

pub struct Params {
    /// Volume of everything heard; below `SILENT_BELOW_DB` it is off.
    pub output_gain_db: Param,
    /// Bass and treble of everything heard, in dB; 0 leaves the sound as it is.
    pub low_db: Param,
    pub high_db: Param,
    /// 0 bypasses echo and reverb, whatever their knobs say. 1 is the default.
    pub effects: Param,
    /// Reverb dry/wet, 0 = dry only, 1 = reverb only.
    pub reverb_mix: Param,
    /// 0 = small room, 1 = large hall.
    pub room: Param,
    /// RT60 in seconds.
    pub decay_s: Param,
    /// 0 = dark (heavy damping), 1 = bright.
    pub tone: Param,
    /// 0 = plain room, 1 = small wooden room: dense, dark early reflections, warm low mids, a shorter tail.
    pub wood: Param,
    /// Level of the echoes added to the signal, 0 = off.
    pub echo_mix: Param,
    pub echo_ms: Param,
    pub echo_feedback: Param,
    /// How late the microphone hears the output, measured by `latency`: a take to the click is cut that much later.
    pub latency_ms: Param,
    /// 1: the guitar itself is heard too, not only the loops; never over a loudspeaker. 0 is the default.
    pub monitor: Param,
    /// 0 nobody can tell, 1 no, 2 yes; see `headphones`.
    headphones: AtomicU8,
}

/// The volume knob goes one step further down than this, to silence.
pub const SILENT_BELOW_DB: f32 = -12.0;

/// Name, minimum, maximum and default of each knob the control side may set.
/// The defaults are a usual start for an acoustic guitar: a small, warm room at 20-30 % mix with a decay of
/// about 1.5 s, and a soft echo with a few repeats.
pub const KNOBS: [(&str, f32, f32, f32); 14] = [
    ("output_gain_db", SILENT_BELOW_DB - 1.0, 12.0, -6.0),
    ("low_db", -12.0, 12.0, 0.0),
    ("high_db", -12.0, 12.0, 0.0),
    ("effects", 0.0, 1.0, 1.0),
    ("reverb_mix", 0.0, 1.0, 0.25),
    ("room", 0.0, 1.0, 0.4),
    ("decay_s", 0.3, 8.0, 1.5),
    ("tone", 0.0, 1.0, 0.45),
    ("wood", 0.0, 1.0, 0.5),
    ("echo_mix", 0.0, 1.0, 0.2),
    ("echo_ms", 30.0, 1500.0, 300.0),
    ("echo_feedback", 0.0, 0.9, 0.3),
    ("latency_ms", 0.0, 1000.0, 0.0),
    ("monitor", 0.0, 1.0, 0.0),
];

impl Default for Params {
    fn default() -> Self {
        let d = |name: &str| KNOBS.iter().find(|k| k.0 == name).map_or(0.0, |k| k.3);
        Self {
            output_gain_db: Param::new(d("output_gain_db")),
            low_db: Param::new(d("low_db")),
            high_db: Param::new(d("high_db")),
            effects: Param::new(d("effects")),
            reverb_mix: Param::new(d("reverb_mix")),
            room: Param::new(d("room")),
            decay_s: Param::new(d("decay_s")),
            tone: Param::new(d("tone")),
            wood: Param::new(d("wood")),
            echo_mix: Param::new(d("echo_mix")),
            echo_ms: Param::new(d("echo_ms")),
            echo_feedback: Param::new(d("echo_feedback")),
            latency_ms: Param::new(d("latency_ms")),
            monitor: Param::new(d("monitor")),
            headphones: AtomicU8::new(0),
        }
    }
}

impl Params {
    fn knob(&self, name: &str) -> Option<&Param> {
        Some(match name {
            "output_gain_db" => &self.output_gain_db,
            "low_db" => &self.low_db,
            "high_db" => &self.high_db,
            "effects" => &self.effects,
            "reverb_mix" => &self.reverb_mix,
            "room" => &self.room,
            "decay_s" => &self.decay_s,
            "tone" => &self.tone,
            "wood" => &self.wood,
            "echo_mix" => &self.echo_mix,
            "echo_ms" => &self.echo_ms,
            "echo_feedback" => &self.echo_feedback,
            "latency_ms" => &self.latency_ms,
            "monitor" => &self.monitor,
            _ => return None,
        })
    }

    /// Sets a knob from `KNOBS`, clamped to its range; `false` for an unknown name or a value that is no number.
    pub fn set(&self, name: &str, value: f32) -> bool {
        let (Some(param), Some(&(_, lo, hi, _))) = (self.knob(name), KNOBS.iter().find(|k| k.0 == name)) else {
            return false;
        };
        if !value.is_finite() {
            return false;
        }
        param.set(value.clamp(lo, hi));
        true
    }

    pub fn get(&self, name: &str) -> Option<f32> {
        self.knob(name).map(Param::get)
    }

    /// Whether headphones are connected; `None` when nobody can tell.
    pub fn headphones(&self) -> Option<bool> {
        match self.headphones.load(Ordering::Relaxed) {
            0 => None,
            v => Some(v == 2),
        }
    }

    pub fn set_headphones(&self, connected: Option<bool>) {
        self.headphones.store(connected.map_or(0, |yes| 1 + yes as u8), Ordering::Relaxed);
    }
}

/// Follows a target with a one-pole lowpass, so knob changes don't click.
pub(crate) struct Smoothed {
    value: f32,
    coef: f32,
}

impl Smoothed {
    pub fn new(sample_rate: f32, ms: f32, value: f32) -> Self {
        Self { value, coef: 1.0 - (-1000.0 / (ms * sample_rate)).exp() }
    }

    pub fn next(&mut self, target: f32) -> f32 {
        self.value += (target - self.value) * self.coef;
        self.value
    }

    /// Goes to `value` at once.
    pub fn reset(&mut self, value: f32) {
        self.value = value;
    }
}

pub(crate) fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_clamps_and_rejects_unknown_names() {
        let p = Params::default();
        assert!(p.set("echo_feedback", 5.0));
        assert_eq!(p.get("echo_feedback"), Some(0.9));
        assert!(!p.set("nope", 1.0));
        assert!(!p.set("room", f32::NAN));
        assert_eq!(p.get("room"), KNOBS.iter().find(|k| k.0 == "room").map(|k| k.3));
    }

    #[test]
    fn every_knob_has_a_param() {
        let p = Params::default();
        for (name, _, _, default) in KNOBS {
            assert_eq!(p.get(name), Some(default), "{name}");
        }
    }
}
