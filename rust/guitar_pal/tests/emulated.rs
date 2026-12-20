//! End to end on the emulated device: a `Player` strums into `[audio.in]`, the test taps like the UI, and
//! what the looper did and what came out is measured. Run with `--nocapture` to see the report.

mod common;

use common::*;
use guitar_pal::looper::{LoopAction, LoopStatus};
use guitar_pal::{Command, Params, Status};

/// Samples at or above this count as clipped.
const CLIP: f32 = 0.99;

fn report(name: &str, take: &Take, run: &Run) {
    let left = run.left();
    let clipped = left.iter().filter(|s| s.abs() >= CLIP).count();
    println!("== {name}");
    println!("   input  peak {:.3} rms {:.4}", peak(&take.audio), rms(&take.audio));
    println!("   output peak {:.3} rms {:.4} clipped {clipped}", peak(&left), rms(&left));
    for (t, e) in &run.events {
        println!("   {t:7.2} s  {e:?}");
    }
}

#[test]
fn baseline_four_bars_four_times() {
    let player = Player::default();
    let take = player.play();
    let first = take.downbeats[0] as f32 / SR;
    let last = *take.downbeats.last().unwrap() as f32 / SR;
    let session = Session::start(Params::default(), 4.0);
    let taps = [tap(first - 0.1, LoopAction::Select, Some("Verse")), tap(last, LoopAction::Select, Some("Verse"))];
    let run = session.run(&take.audio, &taps, 12.0);
    report("baseline: 4 bars x4 at 90 BPM, grid left at its default", &take, &run);
    assert!(run.events.iter().any(|(_, e)| matches!(e, LoopStatus::Recording { .. })));
}

/// The quietest 50 ms of `v`, as rms: the noise floor.
fn floor(v: &[f32]) -> f32 {
    v.chunks((0.05 * SR) as usize).map(rms).fold(f32::MAX, f32::min)
}

#[test]
#[ignore = "measurement, run with --ignored --nocapture"]
fn measure_levels_through_the_loop() {
    for level in [0.12, 0.4, 0.9] {
        let player = Player { level, repeats: 1, ..Player::default() };
        let take = player.play();
        let first = take.downbeats[0] as f32 / SR;
        let last = *take.downbeats.last().unwrap() as f32 / SR;
        let session = Session::start(Params::default(), 4.0);
        let taps = [tap(first - 0.1, LoopAction::Select, Some("Verse")), tap(last, LoopAction::Select, Some("Verse"))];
        let run = session.run(&take.audio, &taps, 12.0);
        let left = run.left();
        let live = &left[take.downbeats[0]..*take.downbeats.last().unwrap()];
        let only_loop = &left[left.len() - (8.0 * SR) as usize..];
        let clipped = left.iter().filter(|s| s.abs() >= CLIP).count();
        println!(
            "level {level:.2}: in peak {:.3} floor {:.5} | live out peak {:.3} | loop alone peak {:.3} rms {:.4} floor {:.5} | clipped {clipped}",
            peak(&take.audio),
            floor(&take.audio),
            peak(live),
            peak(only_loop),
            rms(only_loop),
            floor(only_loop)
        );
        for (t, e) in &run.events {
            println!("   {t:7.2} s  {e:?}");
        }
        drop(session);
    }
}

#[test]
#[ignore = "measurement, run with --ignored --nocapture"]
fn measure_noise_of_a_silent_loop() {
    let mut noise = Noise::new(5);
    let input: Vec<f32> = (0..(10.0 * SR) as usize).map(|_| 0.001 * noise.next()).collect();
    for (name, params) in [
        ("default", Params::default()),
        ("dry", {
            let p = Params::default();
            p.set("reverb_mix", 0.0);
            p.set("echo_mix", 0.0);
            p
        }),
    ] {
        let session = Session::start(params, 4.0);
        let taps = [tap(0.5, LoopAction::Select, Some("Verse")), tap(8.0, LoopAction::Select, Some("Verse"))];
        let run = session.run(&input, &taps, 8.0);
        let left = run.left();
        let tail = &left[left.len() - (6.0 * SR) as usize..];
        println!(
            "{name}: input noise rms {:.5}, live out rms {:.5}, loop alone rms {:.5}",
            rms(&input),
            rms(&left[(1.0 * SR) as usize..(2.0 * SR) as usize]),
            rms(tail)
        );
        drop(session);
    }
}

/// How much later than it should the loop plays after the input ended, in s, per second of it: the output there
/// against the live output of the pass it holds (the pass before `end`), `period` samples before.
fn lag_after(left: &[f32], from: usize, end: usize, period: f32) -> Vec<f32> {
    let env: Vec<f32> = left.chunks(48).map(|c| c.iter().map(|s| s.abs()).sum::<f32>()).collect();
    let (ms, period) = (|samples: usize| samples / 48, period / 48.0);
    let mut out = Vec::new();
    let mut t = ms(from);
    while t + 1000 < env.len() {
        let m = ((t as f32 - ms(end) as f32) / period).ceil().max(1.0);
        let src = (t as f32 - m * period).round() as isize;
        let corr = |k: isize| -> f32 { (0..1000).map(|i| env[t + i] * env[(src + k + i as isize) as usize]).sum() };
        let best = (-100..=100).max_by(|&a, &b| corr(a).total_cmp(&corr(b))).unwrap();
        out.push(-best as f32 / 1000.0);
        t += 1000;
    }
    out
}

#[test]
fn the_record_button_finds_four_bars_and_plays_on_in_time() {
    let player = Player::default();
    let played = player.play();
    let first = played.downbeats[0] as f32 / SR;
    let last = *played.downbeats.last().unwrap() as f32 / SR;
    let params = Params::default();
    params.set("monitor", 1.0);
    let session = Session::start(params, 4.0);
    // Sloppy taps: well before the first strum and a bit after the last downbeat.
    let run = session.run(&played.audio, &[take(first - 0.8), take(last + 0.2)], 10.0);
    report("record button: 4 bars x4 at 90 BPM", &played, &run);
    let took = run.events.iter().find_map(|(_, e)| match e {
        LoopStatus::Took { slot, bars, bpm, passes, .. } => Some((*slot, *bars, *bpm, *passes)),
        _ => None,
    });
    let (slot, bars, bpm, passes) = took.expect("a loop");
    assert_eq!((slot, bars), (0, 4));
    assert!((bpm - 90.0).abs() < 0.5, "{bpm}");
    assert!(passes >= 3, "{passes}");
    assert_eq!(session.guitar.slot_names()[0], "Verse");
    let left = run.left();
    let end = ((last + 0.2) * SR) as usize;
    let lag = lag_after(&left, played.audio.len(), end, 4.0 * player.bar_s() * SR);
    println!("   the loop after the input, late by: {lag:.3?} s");
    assert!(lag.len() >= 5 && lag.iter().all(|m| m.abs() < 0.01), "{lag:?}");
}

/// The effects stage runs after the looper: a loop taken with the output turned down plays loud once it is up.
#[test]
fn loops_are_recorded_clean_and_the_effects_apply_afterwards() {
    let player = Player::default();
    let played = player.play();
    let first = played.downbeats[0] as f32 / SR;
    let last = *played.downbeats.last().unwrap() as f32 / SR;
    let params = Params::default();
    params.set("output_gain_db", -40.0);
    let session = Session::start(params, 4.0);
    let run = session.run(&played.audio, &[take(first - 0.1), take(last + 0.1)], 2.0);
    assert!(took(&run).is_some(), "{:?}", run.events);
    session.guitar.params().set("output_gain_db", 0.0);
    let after = session.run(&[], &[], 6.0).left();
    let (input, out) = (rms(&played.audio), rms(&after[(SR as usize)..]));
    println!("   input rms {input:.4}, the loop afterwards {out:.4}");
    assert!(out > 0.5 * input, "{out} vs {input}");
}

fn took(run: &Run) -> Option<(usize, u32, f32, Vec<u32>)> {
    run.events.iter().find_map(|(_, e)| match e {
        LoopStatus::Took { slot, bars, bpm, choices, .. } => Some((*slot, *bars, *bpm, choices.clone())),
        _ => None,
    })
}

#[test]
fn a_second_part_keeps_the_tempo_and_a_song_plays_both() {
    let verse = Player { repeats: 3, ..Player::default() };
    let session = Session::start(Params::default(), 4.0);
    let played = verse.play();
    let (first, last) = (played.downbeats[0] as f32 / SR, *played.downbeats.last().unwrap() as f32 / SR);
    let run = session.run(&played.audio, &[take(first - 0.5), take(last + 0.1)], 3.0);
    let (_, _, bpm, _) = took(&run).expect("the verse");

    // The chorus, a little faster, played once and a half: no repetition, so whole bars of the verse's tempo.
    let chorus = Player { bpm: 91.0, progression: vec![AM, F, C, G], repeats: 1, seed: 11, ..Player::default() };
    let played = chorus.play();
    let (first, last) = (played.downbeats[0] as f32 / SR, *played.downbeats.last().unwrap() as f32 / SR);
    let run = session.run(&played.audio, &[take(first - 0.3), take(last + 0.1)], 3.0);
    report("second part", &played, &run);
    let live = &run.left()[((first + 2.0) * SR) as usize..(last * SR) as usize];
    assert!(peak(live) < 1e-3, "over the loudspeaker the guitar itself stays quiet: {}", peak(live));
    let (slot, bars, chorus_bpm, choices) = took(&run).expect("the chorus");
    assert_eq!((slot, bars, chorus_bpm), (1, 4, bpm));
    assert_eq!(choices, [4]);
    assert_eq!(session.guitar.slot_names()[..2], ["Verse".to_string(), "Chorus".to_string()]);

    let song = Command::Song { parts: vec![(0, 1), (1, 2)], endless: false };
    let run = session.run(&vec![0.0; (0.2 * SR) as usize], &[Tap { at_s: 0.1, command: song }], 40.0);
    let playing: Vec<(f32, usize)> = run
        .events
        .iter()
        .filter_map(|(t, e)| match e {
            LoopStatus::Playing { slot } => Some((*t, *slot)),
            _ => None,
        })
        .collect();
    println!("   song: {playing:.2?}");
    let pass = 4.0 * 60.0 / bpm * 4.0;
    let slots: Vec<usize> = playing.iter().map(|p| p.1).collect();
    assert_eq!(slots[..3], [0, 1, 0], "{playing:?}");
    for (w, times) in playing.windows(2).zip([1.0, 2.0]) {
        assert!((w[1].0 - w[0].0 - times * pass).abs() < 0.05, "{playing:?}");
    }
}

#[test]
fn a_retake_replaces_the_part_and_keeps_its_name() {
    let session = Session::start(Params::default(), 4.0);
    let verse = Player { repeats: 3, ..Player::default() }.play();
    let (first, last) = (verse.downbeats[0] as f32 / SR, *verse.downbeats.last().unwrap() as f32 / SR);
    session.run(&verse.audio, &[take(first - 0.5), take(last + 0.1)], 3.0);

    // Alone in the looper, the new take sets the tempo anew.
    let again = Player { bpm: 120.0, progression: vec![AM, F, C, G], repeats: 3, seed: 5, ..Player::default() }.play();
    let (first, last) = (again.downbeats[0] as f32 / SR, *again.downbeats.last().unwrap() as f32 / SR);
    let retake = Tap { at_s: first - 0.5, command: Command::Retake { slot: 0 } };
    let run = session.run(&again.audio, &[retake, take(last + 0.1)], 3.0);
    report("retake", &again, &run);
    let (slot, bars, bpm, _) = took(&run).expect("the retake");
    assert_eq!((slot, bars), (0, 4));
    assert!((bpm - 120.0).abs() < 0.5, "{bpm}");
    assert_eq!(session.guitar.slot_names()[0], "Verse");
    assert_eq!(session.guitar.loop_state().slot_bars.iter().filter(|&&b| b > 0).count(), 1);
}

#[test]
fn the_flower_sees_the_playing_while_the_speaker_leaves_it_out() {
    let mut session = Session::start(Params::default(), 1.0);
    let run = session.run(&sine(220.0, 0.2, 0.3), &[], 0.0);
    let (mut spectrum, mut wave) = ([0.0; 64], [0.0; 128]);
    let (mic, out) = session.guitar.analyze(&mut spectrum, &mut wave);
    println!("mic rms {mic:.4}, display out rms {out:.4}, played out rms {:.4}", rms(&run.left()));
    assert!(mic > 0.05, "the microphone reaches the display: {mic}");
    assert!(spectrum.iter().any(|&s| s > 0.5), "and its spectrum: {spectrum:?}");
    assert!(out < 0.2 * mic, "the output stays as it was, without the guitar: {out}");
}

/// A steady tone at the mic, as a loop sounds when the phone hears it back. Only with the monitor on can it be
/// feedback; with the guitar left out of the speaker the guard must not notch or turn anything down.
#[test]
fn the_guard_only_acts_while_the_guitar_is_in_the_speaker() {
    let fought = |monitor: f32| {
        let params = Params::default();
        params.set("monitor", monitor);
        let session = Session::start(params, 1.0);
        session.run(&sine(1000.0, 3.0, 0.5), &[], 0.2);
        let st = session.guitar.status();
        st.iter().filter(|s| matches!(s, Status::Notch { .. } | Status::Duck { .. })).count()
    };
    let (off, on) = (fought(0.0), fought(1.0));
    println!("guard acted: monitor off {off}, monitor on {on}");
    assert!(on > 0, "with the monitor on the steady tone is fought as a howl");
    assert_eq!(off, 0, "with the monitor off nothing is fought");
}
