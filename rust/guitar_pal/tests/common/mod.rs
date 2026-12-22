//! The emulated guitarist and the emulated phone: a `Player` makes what a human strums into a phone mic, a
//! `Session` feeds it to a `Guitar` on the emulated device (`[audio.in]`), taps like the UI and collects what
//! comes out (`[audio.out]`, `[loop.status]`).
#![allow(dead_code)]

use std::f32::consts::TAU;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use guitar_pal::audio::{self, AudioOptions};
use guitar_pal::looper::{LoopAction, LoopStatus};
use guitar_pal::{Command, Guitar, Params};
use mq_bridge::get_or_create_channel;
use mq_bridge::models::MemoryConfig;

pub const SR: f32 = 48_000.0;
const BLOCK: usize = 480;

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

    /// Roughly normal, from the sum of four uniforms; `sd` its standard deviation.
    pub fn gauss(&mut self, sd: f32) -> f32 {
        (self.next() + self.next() + self.next() + self.next()) * 0.866 * sd
    }
}

/// Frequencies of open chords, low to high strings.
pub const G: &[f32] = &[98.0, 123.5, 146.8, 196.0, 246.9, 392.0];
pub const D: &[f32] = &[146.8, 220.0, 293.7, 370.0];
pub const EM: &[f32] = &[82.4, 123.5, 164.8, 196.0, 246.9, 329.6];
pub const C: &[f32] = &[130.8, 164.8, 196.0, 261.6, 329.6];
pub const AM: &[f32] = &[110.0, 164.8, 220.0, 261.6, 329.6];
pub const F: &[f32] = &[87.3, 130.8, 174.6, 220.0, 261.6, 349.2];

/// How a human plays: the progression (one chord a bar), strums a bar, and how unsteady.
#[derive(Clone)]
pub struct Player {
    pub bpm: f32,
    pub beats_per_bar: u32,
    pub progression: Vec<&'static [f32]>,
    /// Times the progression is played.
    pub repeats: u32,
    /// Strums per beat (1 = quarters, 2 = eighths).
    pub strums_per_beat: u32,
    /// Standard deviation of each strum's timing, in s.
    pub jitter_s: f32,
    /// Tempo drift over the whole take, e.g. 0.02 = 2 % faster at the end.
    pub drift: f32,
    /// Peak level of a strum before the mic.
    pub level: f32,
    /// Silence before the first strum, in s.
    pub lead_in_s: f32,
    /// Silence after the last strum rang out, in s.
    pub tail_s: f32,
    /// Mic noise floor, linear.
    pub noise: f32,
    pub seed: u32,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            bpm: 90.0,
            beats_per_bar: 4,
            progression: vec![G, D, EM, C],
            repeats: 4,
            strums_per_beat: 1,
            jitter_s: 0.015,
            drift: 0.0,
            level: 0.12,
            lead_in_s: 1.0,
            tail_s: 1.5,
            noise: 0.001,
            seed: 3,
        }
    }
}

/// What a `Player` played, with the truth to measure against.
pub struct Take {
    pub audio: Vec<f32>,
    /// Sample of each strum on a bar line (the "one"), in order.
    pub downbeats: Vec<usize>,
    /// Samples per pass of the progression, at the start tempo.
    pub pass: f32,
}

impl Player {
    pub fn bar_s(&self) -> f32 {
        60.0 / self.bpm * self.beats_per_bar as f32
    }

    pub fn play(&self) -> Take {
        let bars = self.progression.len() * self.repeats as usize;
        let mut noise = Noise::new(self.seed);
        let lead = (self.lead_in_s * SR) as usize;
        let total_s = self.lead_in_s + bars as f32 * self.bar_s() * (1.0 + self.drift.abs()) + 2.5 + self.tail_s;
        let mut out = vec![0.0f32; (total_s * SR) as usize];
        let mut downbeats = Vec::new();
        let strums = bars * (self.beats_per_bar * self.strums_per_beat) as usize;
        let mut t = 0.0f32;
        for k in 0..strums {
            let progress = k as f32 / strums as f32;
            let step = 60.0 / (self.bpm * (1.0 + self.drift * progress)) / self.strums_per_beat as f32;
            let per_bar = (self.beats_per_bar * self.strums_per_beat) as usize;
            let bar = k / per_bar;
            let on_one = k % per_bar == 0;
            let at = lead as isize + ((t + noise.gauss(self.jitter_s)) * SR) as isize;
            let at = at.max(0) as usize;
            if on_one {
                downbeats.push(at);
            }
            let chord = self.progression[bar % self.progression.len()];
            let down = k % 2 == 0 || self.strums_per_beat == 1;
            let accent = if on_one {
                1.0
            } else if k % self.strums_per_beat as usize == 0 {
                0.8
            } else {
                0.55
            };
            let level = self.level * accent * (1.0 + noise.gauss(0.1));
            // The next strum damps this one: each rings about one step and a bit.
            let ring = ((step * 1.6) * SR) as usize;
            strum(&mut out, at, ring, chord, down, level, &mut noise);
            t += step;
        }
        let ring_out = (2.5 * SR) as usize;
        // The last chord rings out.
        let chord = self.progression[0];
        let end = (lead as f32 + t * SR) as usize;
        downbeats.push(end);
        strum(&mut out, end, ring_out, chord, true, self.level, &mut noise);
        out.truncate((end + ring_out + (self.tail_s * SR) as usize).min(out.len()));
        let mut lp = 0.0f32;
        for s in &mut out {
            // A phone mic: a gentle low-pass at about 6 kHz and a noise floor.
            lp += 0.55 * (*s - lp);
            *s = lp + self.noise * noise.next();
        }
        Take { audio: out, downbeats, pass: self.progression.len() as f32 * self.bar_s() * SR }
    }
}

fn strum(out: &mut [f32], at: usize, ring: usize, chord: &[f32], down: bool, level: f32, noise: &mut Noise) {
    let n = chord.len();
    for i in 0..n {
        let s = if down { i } else { n - 1 - i };
        let start = at + i * 240;
        if start >= out.len() {
            return;
        }
        let end = (start + ring).min(out.len());
        pluck(&mut out[start..end], chord[s], level / (n as f32).sqrt(), noise);
    }
}

fn pluck(out: &mut [f32], freq: f32, level: f32, noise: &mut Noise) {
    let len = (SR / freq) as usize;
    let mut buf: Vec<f32> = (0..len).map(|_| noise.next() * level).collect();
    let n = out.len();
    let mut i = 0;
    for (k, y) in out.iter_mut().enumerate() {
        let next = (i + 1) % len;
        let v = 0.497 * (buf[i] + buf[next]);
        // Damped by the hand at the end of its ring.
        let damp = if k + 2400 > n { (n - k) as f32 / 2400.0 } else { 1.0 };
        *y += buf[i] * damp;
        buf[i] = v;
        i = next;
    }
}

/// A sine, e.g. as a test tone.
pub fn sine(freq: f32, seconds: f32, level: f32) -> Vec<f32> {
    (0..(seconds * SR) as usize).map(|i| level * (TAU * freq * i as f32 / SR).sin()).collect()
}

pub fn peak(v: &[f32]) -> f32 {
    v.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

pub fn rms(v: &[f32]) -> f32 {
    (v.iter().map(|s| s * s).sum::<f32>() / v.len().max(1) as f32).sqrt()
}

/// A tap on the UI at a moment of the input.
pub struct Tap {
    pub at_s: f32,
    pub command: Command,
}

pub fn tap(at_s: f32, action: LoopAction, slot: Option<&'static str>) -> Tap {
    Tap { at_s, command: Command::Loop { action, slot: slot.map(String::from), late_ms: 0 } }
}

/// The record button.
pub fn take(at_s: f32) -> Tap {
    Tap { at_s, command: Command::Take }
}

/// What came out of a run.
pub struct Run {
    /// Stereo, interleaved, one frame per input frame.
    pub out: Vec<f32>,
    pub events: Vec<(f32, LoopStatus)>,
}

impl Run {
    pub fn left(&self) -> Vec<f32> {
        self.out.iter().step_by(2).copied().collect()
    }
}

/// Keeps the emulated device running in real time for `seconds`, while the test waits for the `Guitar`.
pub fn feed_silence(seconds: f32) {
    let inp = get_or_create_channel(&MemoryConfig::new(audio::IN, Some(audio::memory::CAPACITY)));
    for _ in 0..(seconds * SR) as usize / BLOCK {
        inp.sender.send_blocking(vec![audio::memory::pcm(&[0.0; BLOCK])]).expect("feed the emulated mic");
        std::thread::sleep(Duration::from_secs_f32(BLOCK as f32 / SR));
    }
}

/// Held by each `Session` while it lives: the emulated device's topics are process-wide.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// One `Guitar` on the emulated device. Only one runs at a time: a second `start` waits for the first to drop.
pub struct Session {
    pub guitar: Guitar,
    /// Input frames per wall-clock frame: 1 is real time.
    pub speed: f32,
    // Dropped after the guitar.
    _turn: MutexGuard<'static, ()>,
}

impl Session {
    pub fn start(params: Params, speed: f32) -> Self {
        let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let opts = AudioOptions { emulated: true, ..AudioOptions::default() };
        let guitar = Guitar::start(opts, Some(std::sync::Arc::new(params))).expect("start the emulated guitar");
        Self { guitar, speed, _turn: turn }
    }

    /// Feeds `input`, taps at the given moments, then `after_s` of silence, and collects the output.
    pub fn run(&self, input: &[f32], taps: &[Tap], after_s: f32) -> Run {
        let inp = get_or_create_channel(&MemoryConfig::new(audio::IN, Some(audio::memory::CAPACITY)));
        let outp = get_or_create_channel(&MemoryConfig::new(audio::OUT, Some(audio::memory::CAPACITY)));
        let silence = vec![0.0f32; (after_s * SR) as usize];
        let total = input.len() + silence.len();
        let mut out = Vec::with_capacity(2 * total);
        let mut events = Vec::new();
        let mut taps: Vec<&Tap> = taps.iter().collect();
        taps.sort_by(|a, b| a.at_s.total_cmp(&b.at_s));
        let mut next_tap = 0;
        let start = Instant::now();
        let mut fed = 0usize;
        let collect = |out: &mut Vec<f32>, events: &mut Vec<(f32, LoopStatus)>| {
            for m in outp.drain_messages() {
                out.extend(audio::memory::samples(&m));
            }
            for e in self.guitar.loop_events() {
                events.push((out.len() as f32 / 2.0 / SR, e));
            }
        };
        while fed < total {
            let n = BLOCK.min(total - fed);
            let block: Vec<f32> = (fed..fed + n).map(|i| if i < input.len() { input[i] } else { 0.0 }).collect();
            while next_tap < taps.len() && taps[next_tap].at_s * SR <= fed as f32 {
                // Like a finger: the tap goes in once the device has played up to that moment.
                while (out.len() / 2) < fed {
                    collect(&mut out, &mut events);
                    std::thread::sleep(Duration::from_micros(200));
                }
                self.guitar.send(&taps[next_tap].command).expect("tap");
                std::thread::sleep(Duration::from_millis(3));
                next_tap += 1;
            }
            inp.sender.send_blocking(vec![audio::memory::pcm(&block)]).expect("feed the emulated mic");
            fed += n;
            let due = Duration::from_secs_f32(fed as f32 / SR / self.speed);
            if let Some(wait) = due.checked_sub(start.elapsed()) {
                std::thread::sleep(wait);
            }
            collect(&mut out, &mut events);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while out.len() / 2 < total && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
            collect(&mut out, &mut events);
        }
        std::thread::sleep(Duration::from_millis(50));
        collect(&mut out, &mut events);
        Run { out, events }
    }
}
