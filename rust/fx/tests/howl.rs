mod common;

use std::sync::Arc;

use common::{CHORDS, Noise, SR, guitar, howl, level_at};
use fx::howl::{Detector, Suppressor};
use fx::{Chain, Params};

fn detections(signal: &[f32]) -> Vec<f32> {
    let mut detector = Detector::new(SR);
    let mut found = Vec::new();
    detector.push(signal, |howls| found.extend(howls.iter().map(|h| h.freq)));
    found
}

fn mix(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(x, y)| x + y).collect()
}

#[test]
fn strummed_chords_are_no_howl() {
    let found = detections(&guitar(&CHORDS, 0.8, 8.0, 0.3));
    assert!(found.is_empty(), "false detections at {:?}", &found[..found.len().min(10)]);
}

#[test]
fn slow_strums_with_long_sustain_are_no_howl() {
    let found = detections(&guitar(&CHORDS, 2.5, 10.0, 0.4));
    assert!(found.is_empty(), "false detections at {:?}", &found[..found.len().min(10)]);
}

#[test]
fn loud_strums_near_the_microphone_are_no_howl() {
    let found = detections(&guitar(&CHORDS, 1.5, 10.0, 1.0));
    assert!(found.is_empty(), "false detections at {:?}", &found[..found.len().min(10)]);
}

#[test]
fn a_growing_sine_under_the_guitar_is_found() {
    let signal = mix(&guitar(&CHORDS, 0.8, 4.0, 0.2), &howl(1234.0, -45.0, 20.0, -10.0, 4.0));
    let found = detections(&signal);
    assert!(!found.is_empty(), "howl not found");
    assert!(found.iter().all(|f| (f / 1234.0 - 1.0).abs() < 0.01), "found {:?}", &found[..found.len().min(10)]);
}

#[test]
fn a_steady_howl_is_found() {
    let found = detections(&howl(3100.0, -20.0, 0.0, -20.0, 2.0));
    assert!(found.iter().any(|f| (f / 3100.0 - 1.0).abs() < 0.01));
}

#[test]
fn a_shrill_howl_above_8_khz_is_found() {
    let found = detections(&howl(10_500.0, -30.0, 0.0, -30.0, 2.0));
    assert!(found.iter().any(|f| (f / 10_500.0 - 1.0).abs() < 0.01), "found {:?}", &found[..found.len().min(10)]);
}

#[test]
fn a_howl_that_clips_the_microphone_is_found() {
    let clipped: Vec<f32> = howl(3100.0, 0.0, 0.0, 0.0, 2.0).iter().map(|x| (x * 3.0).clamp(-0.9, 0.9)).collect();
    let found = detections(&clipped);
    assert!(found.iter().any(|f| (f / 3100.0 - 1.0).abs() < 0.01), "found {:?}", &found[..found.len().min(10)]);
}

#[test]
fn a_notch_follows_its_drifting_howl() {
    // Moving the phone shifts the room's resonance: 1800 Hz glides to 1880 Hz (+4.4 %, still the same notch).
    let (from, to, seconds) = (1800.0f32, 1880.0f32, 4.0);
    let mut phase = 0.0f32;
    let signal: Vec<f32> = (0..(seconds * SR) as usize)
        .map(|i| {
            phase += std::f32::consts::TAU * (from + (to - from) * i as f32 / (seconds * SR)) / SR;
            0.1 * phase.sin()
        })
        .collect();
    let mut detector = Detector::new(SR);
    let mut suppressor = Suppressor::default();
    let dt = detector.hop_seconds();
    detector.push(&signal, |howls| {
        howls.iter().for_each(|h| suppressor.howl(h));
        suppressor.tick(dt);
    });
    let slots: Vec<_> = suppressor.slots().iter().flatten().collect();
    assert_eq!(slots.len(), 1, "{slots:?}");
    assert!((slots[0].freq / to - 1.0).abs() < 0.006, "notch at {} Hz, howl at {to} Hz", slots[0].freq);
}

/// The phone in a room: its output comes back into the microphone after `delay` samples, through room
/// resonances at `resonances` Hz where the loop gain is `excess_db` above 1. Returns the loudest howl's loudest
/// 100 ms after the first 3 s, when the guard has found it.
fn feedback_loop(guard: bool, resonances: &[f32], excess_db: f32) -> f32 {
    // `delay` holds a whole number of periods of each resonance (multiples of 200 Hz): the loop is in phase there.
    let delay = 240;
    let seconds = 20.0;
    let block = 48;
    let params = Arc::new(Params::default());
    params.set("reverb_mix", 0.0);
    params.set("echo_mix", 0.0);
    params.set("output_gain_db", 0.0);
    let mut chain = Chain::new(SR, params.clone());
    let mut detector = Detector::new(SR);
    let mut suppressor = Suppressor::default();
    let dt = detector.hop_seconds();

    // Room: +12 dB at each resonance, 12 dB less broadband, plus the excess.
    let mut filters: Vec<_> = resonances.iter().map(|&f| (peaking(f, 30.0, 12.0), [0.0f32; 4])).collect();
    let broadband = 10f32.powf((excess_db - 12.0) / 20.0);
    let mut room = |x: f32| {
        let mut y = x;
        for ((b, a), [x1, x2, y1, y2]) in &mut filters {
            let v = b[0] * y + b[1] * *x1 + b[2] * *x2 - a[1] * *y1 - a[2] * *y2;
            (*x2, *x1, *y2, *y1) = (*x1, y, *y1, v);
            y = v;
        }
        y * broadband
    };

    let n = (seconds * SR) as usize;
    let player = guitar(&CHORDS, 1.0, seconds, 0.05);
    let mut noise = Noise::new(3);
    let mut out = vec![0.0f32; n];
    let mut mic = vec![0.0f32; block];
    let (mut l, mut r) = (vec![0.0; block], vec![0.0; block]);
    for start in (0..n).step_by(block) {
        for (i, m) in mic.iter_mut().enumerate() {
            let t = start + i;
            let back = if t >= delay { room(out[t - delay]) } else { 0.0 };
            *m = player[t] + noise.next() * 1e-4 + back;
        }
        chain.process(&mic, &mut l, &mut r);
        for i in 0..block {
            out[start + i] = 0.5 * (l[i] + r[i]);
        }
        if guard {
            detector.push(&mic, |howls| {
                howls.iter().for_each(|h| suppressor.howl(h));
                suppressor.tick(dt);
            });
            suppressor.apply(&params);
        }
    }
    let win = SR as usize / 10;
    let level = |w: usize| resonances.iter().map(|&f| level_at(&out[w * win..(w + 1) * win], f)).fold(0.0, f32::max);
    // HOWL_TRACE=1 cargo test -p fx --test howl -- --nocapture: the loudest howl every 200 ms, in dB.
    if std::env::var("HOWL_TRACE").is_ok() {
        let levels: Vec<String> =
            (0..n / win).step_by(2).map(|w| format!("{:.0}", 20.0 * level(w).max(1e-6).log10())).collect();
        eprintln!("guard {guard}, {resonances:?} +{excess_db} dB: {}", levels.join(" "));
    }
    (3 * SR as usize / win..n / win).map(level).fold(0.0, f32::max)
}

/// Coefficients of a peaking EQ (b, a with a[0] = 1).
fn peaking(hz: f32, q: f32, gain_db: f32) -> ([f32; 3], [f32; 3]) {
    let w = std::f32::consts::TAU * hz / SR;
    let alpha = w.sin() / (2.0 * q);
    let a = 10f32.powf(gain_db / 40.0);
    let a0 = 1.0 + alpha / a;
    (
        [(1.0 + alpha * a) / a0, -2.0 * w.cos() / a0, (1.0 - alpha * a) / a0],
        [1.0, -2.0 * w.cos() / a0, (1.0 - alpha / a) / a0],
    )
}

#[test]
fn the_guard_stops_a_feedback_loop() {
    let without = feedback_loop(false, &[1800.0], 0.3);
    let with = feedback_loop(true, &[1800.0], 0.3);
    assert!(without > 0.3, "the simulated room should howl without the guard: {without}");
    assert!(with < without * 0.05, "with the guard {with}, without {without}");
}

#[test]
fn the_guard_stops_strong_feedback_at_several_frequencies() {
    let room = [2600.0, 4200.0, 6400.0];
    let without = feedback_loop(false, &room, 3.0);
    let with = feedback_loop(true, &room, 3.0);
    assert!(without > 0.3, "the simulated room should howl without the guard: {without}");
    assert!(with < without * 0.05, "with the guard {with}, without {without}");
}
