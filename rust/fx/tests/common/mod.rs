//! Test signals: plucked strings (Karplus-Strong) as a stand-in for a guitar, and a growing sine as a howl.
#![allow(dead_code)]

use std::f32::consts::{PI, TAU};

pub const SR: f32 = 48_000.0;

/// A small deterministic noise source.
pub struct Noise(u32);

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self(seed | 1)
    }

    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// Strums `chords` (frequencies in Hz), one every `every_s` seconds, for `seconds`; a few strings per chord
/// with a small spread, like a pick across the strings.
pub fn guitar(chords: &[&[f32]], every_s: f32, seconds: f32, level: f32) -> Vec<f32> {
    let n = (seconds * SR) as usize;
    let mut out = vec![0.0; n];
    let mut noise = Noise::new(7);
    let mut t = 0.0;
    let mut c = 0;
    while t < seconds {
        let start = (t * SR) as usize;
        for (s, &f) in chords[c % chords.len()].iter().enumerate() {
            pluck(&mut out[(start + s * 400).min(n)..], f, level, &mut noise);
        }
        t += every_s;
        c += 1;
    }
    out
}

/// Strums `chords` (frequencies in Hz; one for a single note) one after another, `every_s` seconds each, with
/// `guitar`'s spread: as when playing, the next strum stops the strings of the one before.
pub fn strum(chords: &[&[f32]], every_s: f32, level: f32) -> Vec<f32> {
    let len = (every_s * SR) as usize;
    let mut noise = Noise::new(11);
    let mut out = vec![0.0; len * chords.len()];
    for (k, chord) in chords.iter().enumerate() {
        let step = &mut out[k * len..(k + 1) * len];
        for (s, &f) in chord.iter().enumerate() {
            pluck(&mut step[(s * 400).min(len)..], f, level, &mut noise);
        }
    }
    out
}

fn pluck(out: &mut [f32], freq: f32, level: f32, noise: &mut Noise) {
    let len = (SR / freq) as usize;
    let mut buf: Vec<f32> = (0..len).map(|_| noise.next() * level).collect();
    let mut i = 0;
    for y in out.iter_mut() {
        let next = (i + 1) % len;
        let v = 0.498 * (buf[i] + buf[next]);
        *y += buf[i];
        buf[i] = v;
        i = next;
    }
}

/// A sine at `freq` that starts at `start_db` and grows by `db_per_s` up to `max_db`.
pub fn howl(freq: f32, start_db: f32, db_per_s: f32, max_db: f32, seconds: f32) -> Vec<f32> {
    (0..(seconds * SR) as usize)
        .map(|i| {
            let t = i as f32 / SR;
            let db = (start_db + db_per_s * t).min(max_db);
            10f32.powf(db / 20.0) * (TAU * freq * t).sin()
        })
        .collect()
}

/// `x` at `SR / 3` (16 kHz), through a windowed-sinc low-pass at 7.2 kHz.
pub fn third(x: &[f32]) -> Vec<f32> {
    const TAPS: usize = 95;
    let fc = 7_200.0 / SR;
    let mid = (TAPS / 2) as isize;
    let h: Vec<f32> = (0..TAPS)
        .map(|i| {
            let n = (i as isize - mid) as f32;
            let sinc = if n == 0.0 { 2.0 * fc } else { (TAU * fc * n).sin() / (PI * n) };
            sinc * (0.5 - 0.5 * (TAU * i as f32 / (TAPS - 1) as f32).cos())
        })
        .collect();
    (0..x.len() / 3)
        .map(|k| {
            let at = |i: usize| usize::try_from(3 * k as isize + i as isize - mid).ok().and_then(|j| x.get(j));
            h.iter().enumerate().map(|(i, &c)| at(i).map_or(0.0, |v| v * c)).sum()
        })
        .collect()
}

pub const CHORDS: [&[f32]; 4] = [
    &[82.4, 123.5, 164.8, 207.7, 246.9, 329.6],
    &[110.0, 164.8, 220.0, 277.2, 329.6],
    &[146.8, 220.0, 293.7, 370.0],
    &[98.0, 123.5, 146.8, 196.0, 246.9, 392.0],
];

pub fn rms(v: &[f32]) -> f32 {
    (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt()
}

/// Level of `freq` in `v`, as the amplitude of a sine (Goertzel).
pub fn level_at(v: &[f32], freq: f32) -> f32 {
    let w = TAU * freq / SR;
    let k = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for &x in v {
        let s = x + k * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    let power = s1 * s1 + s2 * s2 - k * s1 * s2;
    2.0 * power.sqrt() / v.len() as f32
}
