//! The knobs, shared lock-free between the control side and the audio thread.

use std::sync::atomic::{AtomicU32, Ordering};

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

pub const NOTCHES: usize = 8;

/// A notch against acoustic feedback; `depth_db` 0 is off.
pub struct Notch {
    pub freq: Param,
    pub depth_db: Param,
}

pub struct Params {
    pub input_gain_db: Param,
    pub output_gain_db: Param,
    /// Reverb dry/wet, 0 = dry only, 1 = reverb only.
    pub reverb_mix: Param,
    /// 0 = small room, 1 = large hall.
    pub room: Param,
    /// RT60 in seconds.
    pub decay_s: Param,
    /// 0 = dark (heavy damping), 1 = bright.
    pub tone: Param,
    pub predelay_ms: Param,
    /// 0 = plain room, 1 = small wooden room: dense, dark early reflections, warm low mids, a shorter tail.
    pub wood: Param,
    /// Level of the echoes added to the signal, 0 = off.
    pub echo_mix: Param,
    pub echo_ms: Param,
    pub echo_feedback: Param,
    /// 0 = dark repeats, 1 = bright.
    pub echo_tone: Param,
    /// How hard the feedback guard works, 0..1 (`howl::Tuning`).
    pub guard_strength: Param,
    /// Set by the feedback guard: ≤ 0 dB, pulls the output down while feedback grows despite the notches.
    pub duck_db: Param,
    /// Shifts where a loop take is cut, to make up for the latency from output to input.
    pub loop_offset_ms: Param,
    /// 1: the guitar itself is heard over the loudspeaker too; 0 (default): only the loops, against feedback.
    pub monitor: Param,
    /// Set by the feedback guard: 1 while the sound may come out of a loudspeaker, 0 with headphones.
    pub speaker: Param,
    /// The paired computer plays the loops. Keep the microphone and the local grid running.
    pub remote_output: Param,
    pub notches: [Notch; NOTCHES],
}

/// Name, minimum, maximum and default of each knob the control side may set.
/// The defaults are a usual start for an acoustic guitar: a small, warm room at 20-30 % mix with a decay of
/// about 1.5 s and 15 ms pre-delay, and a soft echo with a few darker repeats.
pub const KNOBS: [(&str, f32, f32, f32); 15] = [
    ("input_gain_db", -12.0, 24.0, 0.0),
    ("output_gain_db", -40.0, 6.0, -6.0),
    ("reverb_mix", 0.0, 1.0, 0.25),
    ("room", 0.0, 1.0, 0.4),
    ("decay_s", 0.3, 8.0, 1.5),
    ("tone", 0.0, 1.0, 0.45),
    ("predelay_ms", 0.0, 100.0, 15.0),
    ("wood", 0.0, 1.0, 0.5),
    ("echo_mix", 0.0, 1.0, 0.2),
    ("echo_ms", 30.0, 1500.0, 300.0),
    ("echo_feedback", 0.0, 0.9, 0.3),
    ("echo_tone", 0.0, 1.0, 0.35),
    ("guard_strength", 0.0, 1.0, crate::howl::DEFAULT_STRENGTH),
    ("loop_offset_ms", 0.0, 250.0, 0.0),
    ("monitor", 0.0, 1.0, 0.0),
];

impl Default for Params {
    fn default() -> Self {
        let d = |name: &str| KNOBS.iter().find(|k| k.0 == name).map_or(0.0, |k| k.3);
        Self {
            input_gain_db: Param::new(d("input_gain_db")),
            output_gain_db: Param::new(d("output_gain_db")),
            reverb_mix: Param::new(d("reverb_mix")),
            room: Param::new(d("room")),
            decay_s: Param::new(d("decay_s")),
            tone: Param::new(d("tone")),
            predelay_ms: Param::new(d("predelay_ms")),
            wood: Param::new(d("wood")),
            echo_mix: Param::new(d("echo_mix")),
            echo_ms: Param::new(d("echo_ms")),
            echo_feedback: Param::new(d("echo_feedback")),
            echo_tone: Param::new(d("echo_tone")),
            guard_strength: Param::new(d("guard_strength")),
            duck_db: Param::new(0.0),
            loop_offset_ms: Param::new(d("loop_offset_ms")),
            monitor: Param::new(d("monitor")),
            speaker: Param::new(1.0),
            remote_output: Param::new(0.0),
            notches: std::array::from_fn(|_| Notch { freq: Param::new(1000.0), depth_db: Param::new(0.0) }),
        }
    }
}

impl Params {
    fn knob(&self, name: &str) -> Option<&Param> {
        Some(match name {
            "input_gain_db" => &self.input_gain_db,
            "output_gain_db" => &self.output_gain_db,
            "reverb_mix" => &self.reverb_mix,
            "room" => &self.room,
            "decay_s" => &self.decay_s,
            "tone" => &self.tone,
            "predelay_ms" => &self.predelay_ms,
            "wood" => &self.wood,
            "echo_mix" => &self.echo_mix,
            "echo_ms" => &self.echo_ms,
            "echo_feedback" => &self.echo_feedback,
            "echo_tone" => &self.echo_tone,
            "guard_strength" => &self.guard_strength,
            "loop_offset_ms" => &self.loop_offset_ms,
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
