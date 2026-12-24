mod common;

use std::sync::Arc;

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use common::{CHORDS, SR, guitar, rms};
use fx::{Chain, Params};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

fn run(chain: &mut Chain, input: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (vec![0.0; input.len()], vec![0.0; input.len()]);
    for ((x, l), r) in input.chunks(192).zip(l.chunks_mut(192)).zip(r.chunks_mut(192)) {
        chain.process(x, l, r);
    }
    (l, r)
}

#[test]
fn process_does_not_allocate() {
    let params = Arc::new(Params::default());
    params.set("echo_mix", 0.5);
    params.set("low_db", 6.0);
    let mut chain = Chain::new(SR, params);
    let input = guitar(&CHORDS, 0.5, 1.0, 0.3);
    let (mut l, mut r) = (vec![0.0; 256], vec![0.0; 256]);
    for x in input.chunks(256) {
        assert_no_alloc(|| chain.process(x, &mut l[..x.len()], &mut r[..x.len()]));
    }
}

#[test]
fn dry_only_leaves_no_tail() {
    let params = Arc::new(Params::default());
    params.set("reverb_mix", 0.0);
    params.set("echo_mix", 0.0);
    params.set("output_gain_db", 0.0);
    let mut chain = Chain::new(SR, params);
    let mut input = vec![0.0; (SR * 1.5) as usize];
    input[(SR * 0.5) as usize] = 0.5;
    let (l, r) = run(&mut chain, &input);
    let after = (SR * 0.55) as usize;
    assert!(rms(&l[after..]) < 1e-5 && rms(&r[after..]) < 1e-5);
}

#[test]
fn reverb_adds_a_tail_that_dies_away() {
    let params = Arc::new(Params::default());
    params.set("reverb_mix", 0.5);
    params.set("decay_s", 1.5);
    let mut chain = Chain::new(SR, params);
    let mut input = guitar(&CHORDS[..1], 10.0, 0.3, 0.3);
    input.resize((SR * 5.0) as usize, 0.0);
    let (l, r) = run(&mut chain, &input);
    assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() <= 1.0));
    let window = |t: f32| rms(&l[(t * SR) as usize..((t + 0.2) * SR) as usize]);
    assert!(window(0.5) > 1e-3, "tail after the strum: {}", window(0.5));
    assert!(window(4.5) < window(0.5) * 1e-2, "{} vs {}", window(4.5), window(0.5));
}

#[test]
fn reverb_is_about_as_loud_as_the_dry_signal() {
    let level = |mix: f32| {
        let params = Arc::new(Params::default());
        params.set("reverb_mix", mix);
        params.set("output_gain_db", 0.0);
        let mut chain = Chain::new(SR, params);
        let (l, r) = run(&mut chain, &guitar(&CHORDS, 0.6, 4.0, 0.2));
        rms(&l[(SR * 1.0) as usize..]) + rms(&r[(SR * 1.0) as usize..])
    };
    let ratio_db = 20.0 * (level(1.0) / level(0.0)).log10();
    assert!((-9.0..6.0).contains(&ratio_db), "wet vs dry: {ratio_db:.1} dB");
}

#[test]
fn a_loud_input_is_limited() {
    let params = Arc::new(Params::default());
    params.set("output_gain_db", 24.0);
    params.set("low_db", 12.0);
    let mut chain = Chain::new(SR, params);
    let (l, r) = run(&mut chain, &guitar(&CHORDS, 0.5, 2.0, 12.0));
    assert!(l.iter().chain(&r).all(|x| x.abs() <= 1.0));
}

#[test]
fn effects_off_is_the_dry_signal() {
    let input = guitar(&CHORDS, 0.5, 2.0, 0.2);
    let render = |knobs: &[(&str, f32)]| {
        let params = Arc::new(Params::default());
        knobs.iter().for_each(|&(name, value)| assert!(params.set(name, value)));
        run(&mut Chain::new(SR, params), &input)
    };
    let dry = render(&[("reverb_mix", 0.0), ("echo_mix", 0.0)]);
    assert_eq!(render(&[("reverb_mix", 0.8), ("echo_mix", 0.8), ("effects", 0.0)]), dry);
    assert_ne!(render(&[("reverb_mix", 0.8), ("echo_mix", 0.8)]), dry);
}

#[test]
fn low_and_high_change_only_their_end() {
    let level = |hz: f32, knob: &str, db: f32| {
        let params = Arc::new(Params::default());
        params.set("effects", 0.0);
        assert!(params.set(knob, db));
        let input: Vec<f32> =
            (0..SR as usize).map(|i| 0.05 * (std::f32::consts::TAU * hz * i as f32 / SR).sin()).collect();
        let (l, r) = run(&mut Chain::new(SR, params), &input);
        assert_eq!(l, r);
        rms(&l[SR as usize / 2..])
    };
    for (knob, inside, outside) in [("low_db", 80.0, 3000.0), ("high_db", 12000.0, 200.0)] {
        for db in [-12.0, 12.0] {
            let change = |hz| 20.0 * (level(hz, knob, db) / level(hz, knob, 0.0)).log10();
            assert!((change(inside) - db).abs() < 1.5, "{knob} {db} at {inside} Hz: {:.1} dB", change(inside));
            assert!(change(outside).abs() < 0.5, "{knob} {db} at {outside} Hz: {:.1} dB", change(outside));
        }
    }
}
