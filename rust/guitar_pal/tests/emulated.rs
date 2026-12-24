//! End to end on the emulated device: a `Player` strums into `[audio.in]`, the test taps like the UI, and
//! what the looper did and what came out is measured. Run with `--nocapture` to see the report.

mod common;

use common::*;
use guitar_pal::looper::{LoopAction, LoopStatus};
use guitar_pal::{BackingCommand, Command, Export, Import, Params, TakeSettings};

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
    let taps = [tap(first - 0.1, LoopAction::Record, Some("Verse")), tap(last, LoopAction::Record, Some("Verse"))];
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
        let taps = [tap(first - 0.1, LoopAction::Record, Some("Verse")), tap(last, LoopAction::Record, Some("Verse"))];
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
        let taps = [tap(0.5, LoopAction::Record, Some("Verse")), tap(8.0, LoopAction::Record, Some("Verse"))];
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

/// With the metronome the first part is whole bars of its tempo, though the player drifts a little from it.
#[test]
fn the_metronome_sets_the_tempo_of_the_first_part() {
    let player = Player { bpm: 91.0, repeats: 3, ..Player::default() };
    let played = player.play();
    let (first, last) = (played.downbeats[0] as f32 / SR, *played.downbeats.last().unwrap() as f32 / SR);
    let session = Session::start(Params::default(), 4.0);
    let tempo = Tap { at_s: 0.05, command: Command::Tempo { bpm: 90.0, beats_per_bar: 4 } };
    let on = Tap { at_s: 0.1, command: Command::Metronome { on: true } };
    let run = session.run(&played.audio, &[tempo, on, take(first - 0.4), take(last + 0.1)], 3.0);
    report("with the metronome", &played, &run);
    let left = run.left();
    let listening = &left[((first + 0.2) * SR) as usize..(last * SR) as usize];
    assert!(peak(&left[..((first - 0.4) * SR) as usize]) > 0.1, "it clicks before the take");
    assert!(peak(listening) < 1e-3, "and is silent while it listens: {}", peak(listening));
    let (slot, bars, bpm, _) = took(&run).expect("the part");
    assert_eq!((slot, bars, bpm), (0, 4, 90.0));
}

/// Neither the reverb nor the volume changes the click: between two of them it is silent.
#[test]
fn the_metronome_stays_out_of_the_effects() {
    let params = Params::default();
    params.set("reverb_mix", 1.0);
    params.set("output_gain_db", -40.0);
    let session = Session::start(params, 4.0);
    let on = Tap { at_s: 0.1, command: Command::Metronome { on: true } };
    let left = session.run(&[], &[on], 3.0).left();
    let first = left.iter().position(|v| v.abs() > 0.01).expect("a click");
    let after = |s: f32| first + (s * SR) as usize;
    assert!(peak(&left[first..after(0.03)]) > 0.1);
    assert!(peak(&left[after(0.05)..after(0.45)]) < 1e-3, "{}", peak(&left[after(0.05)..after(0.45)]));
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

/// After a retake and after a delete: the loop, its tempo and its name come back and sound as before.
#[test]
fn undo_brings_the_part_from_before_a_retake_and_a_delete_back() {
    let session = Session::start(Params::default(), 4.0);
    let silence = |s: f32| vec![0.0; (s * SR) as usize];
    let undo = || Tap { at_s: 0.1, command: Command::Undo };
    let verse = Player { repeats: 3, ..Player::default() }.play();
    let (first, last) = (verse.downbeats[0] as f32 / SR, *verse.downbeats.last().unwrap() as f32 / SR);
    let run = session.run(&verse.audio, &[take(first - 0.5), take(last + 0.1)], 3.0);
    let (_, _, verse_bpm, _) = took(&run).expect("the verse");
    let loop_level = |run: &Run| rms(&run.left()[run.left().len() - (2.0 * SR) as usize..]);
    let original = loop_level(&run);
    assert_eq!(session.guitar.loop_state().undo, None);

    let again = Player { bpm: 120.0, progression: vec![AM, F, C, G], repeats: 3, seed: 5, ..Player::default() }.play();
    let (first, last) = (again.downbeats[0] as f32 / SR, *again.downbeats.last().unwrap() as f32 / SR);
    let retake = Tap { at_s: first - 0.5, command: Command::Retake { slot: 0 } };
    let run = session.run(&again.audio, &[retake, take(last + 0.1)], 3.0);
    let (_, _, bpm, _) = took(&run).expect("the retake");
    assert!((bpm - 120.0).abs() < 0.5, "{bpm}");

    let run = session.run(&silence(1.0), &[undo()], 4.0);
    let st = session.guitar.loop_state();
    assert!(run.events.iter().any(|(_, e)| *e == LoopStatus::Restored { slot: 0, bars: 4 }), "{:?}", run.events);
    assert_eq!((st.bpm, st.playing, st.slot_bars[0]), (verse_bpm, Some(0), 4));
    let restored = loop_level(&run);
    println!("   the verse's loop {original:.4}, after undo {restored:.4}");
    assert!(restored > 0.5 * original, "the verse plays on: {restored} vs {original}");

    session.run(&silence(1.0), &[tap(0.1, LoopAction::Clear, Some("Verse"))], 1.0);
    let st = session.guitar.loop_state();
    assert_eq!((st.slot_bars[0], st.running, st.undo), (0, false, Some(0)));
    session.run(&silence(1.0), &[undo()], 1.0);
    let st = session.guitar.loop_state();
    assert_eq!((st.bpm, st.playing, st.slot_bars[0], st.undo), (verse_bpm, None, 4, None));
    assert_eq!(session.guitar.slot_names()[0], "Verse");
}

#[test]
fn a_part_and_the_song_are_exported_while_the_part_plays() {
    let session = Session::start(Params::default(), 4.0);
    let verse = Player { repeats: 3, ..Player::default() }.play();
    let (first, last) = (verse.downbeats[0] as f32 / SR, *verse.downbeats.last().unwrap() as f32 / SR);
    let run = session.run(&verse.audio, &[take(first - 0.5), take(last + 0.1)], 1.0);
    let (slot, bars, bpm, _) = took(&run).expect("the verse");
    let dir = std::env::temp_dir().join(format!("guitar_pal_export_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let export = |what: Export, name: &str| {
        let path = dir.join(name);
        let done = session.guitar.export_wav(what, path.clone());
        // The device only runs while there is input: the loop is copied out in its callbacks.
        session.run(&vec![0.0; SR as usize], &[], 1.0);
        done.recv_timeout(std::time::Duration::from_secs(20)).unwrap().unwrap();
        guitar_pal::song::read_wav(&path).unwrap()
    };
    let (rate, part) = export(Export::Part(slot), "part.wav");
    let bar_s = 4.0 * 60.0 / bpm;
    let seconds = |v: &[f32]| v.len() as f32 / 2.0 / SR;
    assert_eq!(rate, SR as u32);
    assert!((seconds(&part) - bars as f32 * bar_s).abs() < 0.001, "{} s", seconds(&part));
    let (_, song) = export(Export::Song(vec![(slot, 2)]), "song.wav");
    let tail = seconds(&song) - 2.0 * bars as f32 * bar_s;
    println!("   part {:.2} s rms {:.4}, song rms {:.4}, tail {tail:.2} s", seconds(&part), rms(&part), rms(&song));
    assert!((0.1..10.0).contains(&tail), "the reverb rings out: {tail} s");
    assert!(rms(&part) > 0.01 && rms(&song) > 0.01);
    assert_eq!(session.guitar.loop_state().playing, Some(slot), "it plays on");
    let done = session.guitar.export_wav(Export::Part(7), dir.join("empty.wav"));
    assert!(done.recv_timeout(std::time::Duration::from_secs(5)).unwrap().is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_imported_song_becomes_parts_that_play() {
    let session = Session::start(Params::default(), 3.0);
    let dir = std::env::temp_dir().join(format!("guitar_pal_parts_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("song.wav");
    let song = Player { repeats: 3, level: 0.3, jitter_s: 0.0, ..Player::default() }.play();
    let stereo: Vec<f32> = song.audio.iter().flat_map(|&s| [s, s]).collect();
    guitar_pal::song::write_wav(&path, SR as u32, &stereo).unwrap();
    let mut import = Import::open(&path, SR as u32, 4).unwrap();
    let line = |bar: usize| song.downbeats[bar] as f64 / SR as f64;
    let section = |name: &str, from: usize, to: usize| {
        let (name, bars) = (name.to_string(), (to - from) as u32);
        guitar_pal::import::Part { name, group: from, start_s: line(from), end_s: line(to), bars }
    };
    import.sheet.sections = vec![section("Verse", 0, 4), section("Bridge", 4, 6), section("Verse", 6, 10)];
    assert_eq!(import.write_parts(&dir, "Mine").unwrap(), [(0, 1), (1, 1), (0, 1)]);

    session.guitar.load_song(&dir, "Mine").unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let silence = vec![0.0; 2 * SR as usize];
    session.run(&silence, &[], 0.0);
    assert_eq!(session.guitar.loop_state().slot_bars[..3], [4, 2, 0]);
    assert_eq!(session.guitar.slot_names()[..2], ["Verse", "Bridge"]);
    for (slot, name) in ["Verse", "Bridge"].into_iter().enumerate() {
        session.guitar.looper(LoopAction::Stop, None).unwrap();
        session.run(&silence, &[], 0.0);
        session.guitar.looper(LoopAction::Play, Some(name)).unwrap();
        let heard = rms(&session.run(&silence, &[], 0.0).left());
        assert_eq!(session.guitar.loop_state().playing, Some(slot));
        assert!(heard > 0.01, "{name} sounds: {heard}");
    }
}

/// A part may be a whole minute and more, without a repetition in it.
#[test]
fn a_part_longer_than_a_minute_is_recorded_whole() {
    // No bar line but the last where the chords so far come again.
    let progression =
        vec![G, D, EM, C, AM, F, C, G, AM, AM, D, G, F, F, C, EM, D, C, G, G, EM, AM, F, D, C, D, D, EM, F, G, AM, C];
    let player = Player { bpm: 100.0, progression, repeats: 1, ..Player::default() };
    let played = player.play();
    let (first, last) = (played.downbeats[0] as f32 / SR, *played.downbeats.last().unwrap() as f32 / SR);
    let session = Session::start(Params::default(), 6.0);
    let run = session.run(&played.audio, &[take(first - 0.5), take(last + 0.1)], 12.0);
    report("record button: 32 bars at 100 BPM", &played, &run);
    let (_, bars, bpm, _) = took(&run).expect("a loop");
    assert_eq!(bars, 32);
    assert!((bpm - 100.0).abs() < 0.5, "{bpm}");
    assert_eq!(session.guitar.loop_state().slot_bars[0], 32);
    assert!(rms(&run.left()[played.audio.len() + (4.0 * SR) as usize..]) > 0.005, "it plays");
}

/// `bars` chords in an order that does not repeat.
fn wandering(bars: usize) -> Vec<&'static [f32]> {
    let chords = [G, D, EM, C, AM, F];
    let mut x = 7u32;
    (0..bars)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            chords[(x >> 16) as usize % chords.len()]
        })
        .collect()
}

/// Longest recording: 10 minutes unless set, and of a longer take only its end.
#[test]
fn a_take_is_as_long_as_the_settings_allow() {
    for (minutes, played_bars, want) in [(None, 100, 100..=100), (Some(1.0), 40, 20..=25)] {
        let player = Player { bpm: 100.0, progression: wandering(played_bars), repeats: 1, ..Player::default() };
        let played = player.play();
        let (first, last) = (played.downbeats[0] as f32 / SR, *played.downbeats.last().unwrap() as f32 / SR);
        let session = Session::start(Params::default(), 12.0);
        if let Some(take_minutes) = minutes {
            let settings = TakeSettings { take_minutes, ..TakeSettings::default() };
            session.guitar.send(&Command::TakeSettings { settings }).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let run = session.run(&played.audio, &[take(first - 0.5), take(last + 0.1)], 60.0);
        report(&format!("{played_bars} bars at 100 BPM, longest recording {minutes:?}"), &played, &run);
        let (_, bars, bpm, _) = took(&run).expect("a loop");
        assert!(want.contains(&bars), "{bars} bars");
        assert!((bpm - 100.0).abs() < 0.5, "{bpm}");
    }
}

/// A whole song as one loop: it loads, plays, exports and comes back when it is saved.
#[test]
fn an_imported_song_becomes_one_loop_that_is_saved_again() {
    let session = Session::start(Params::default(), 3.0);
    let dir = std::env::temp_dir().join(format!("guitar_pal_whole_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("song.wav");
    let song = Player { repeats: 9, level: 0.3, jitter_s: 0.0, ..Player::default() }.play();
    let stereo: Vec<f32> = song.audio.iter().flat_map(|&s| [s, s]).collect();
    guitar_pal::song::write_wav(&path, SR as u32, &stereo).unwrap();
    let import = Import::open(&path, SR as u32, 4).unwrap();
    assert_eq!(import.write_whole(&dir, "Mine").unwrap(), [(0, 1)]);
    let written = guitar_pal::song::read(&dir.join("Mine")).unwrap();
    println!("   {:.1} BPM, {:?}", written.bpm, written.loops);
    assert!(written.loops[0].bars > 32, "{}", written.loops[0].bars);

    let silence = vec![0.0; SR as usize];
    for name in ["Mine", "Again"] {
        session.guitar.load_song(&dir, name).unwrap();
        session.run(&silence, &[], 0.0);
        assert_eq!(session.guitar.loop_state().slot_bars[..2], [written.loops[0].bars, 0]);
        session.guitar.looper(LoopAction::Play, None).unwrap();
        let heard = rms(&session.run(&vec![0.0; 4 * SR as usize], &[], 0.0).left());
        assert!(heard > 0.01, "{name} sounds: {heard}");
        if name == "Mine" {
            // The loop is copied out in the callbacks of the device, which only runs while there is input.
            std::thread::scope(|s| {
                s.spawn(|| feed_silence(2.0));
                session.guitar.save_song(&dir, "Again").unwrap();
            });
        }
    }
    let wav = |name: &str| guitar_pal::song::read_wav(&dir.join(name).join(&written.loops[0].file)).unwrap();
    assert!(wav("Mine") == wav("Again"), "saved as it was imported");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_imported_song_plays_beside_a_loop() {
    let session = Session::start(Params::default(), 3.0);
    let dir = std::env::temp_dir().join(format!("guitar_pal_backing_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("song.wav");
    let song = Player { repeats: 3, level: 0.3, ..Player::default() }.play();
    let stereo: Vec<f32> = song.audio.iter().flat_map(|&s| [s, s]).collect();
    guitar_pal::song::write_wav(&path, SR as u32, &stereo).unwrap();
    let import = Import::open(&path, SR as u32, 4).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let first = &import.sheet.sections[0];
    println!("   {:.1} BPM, {:?}", import.sheet.bpm, import.sheet.sections);
    assert!((import.sheet.bpm - 90.0).abs() < 1.0);
    assert!((first.start_s - song.downbeats[0] as f64 / SR as f64).abs() < 0.04);

    let silence = |s: f32| vec![0.0; (s * SR) as usize];
    let play = |command| {
        session.guitar.backing(command).unwrap();
        session.run(&silence(1.0), &[], 0.0).left()
    };
    let before = rms(&play(BackingCommand::Load(Some(import.track()))));
    let heard = play(BackingCommand::Play(Some(0)));
    let start = (first.start_s * SR as f64).round() as usize;
    let off = (2000..40_000).map(|i| (heard[i] - song.audio[start + i]).abs()).fold(0.0, f32::max);
    assert!(before < 0.001 && off < 0.002, "the song as it is, no effects: {off}, before {before}");
    let quiet = play(BackingCommand::Volume(0.0));
    assert!(rms(&quiet[4800..]) < 0.001, "{}", rms(&quiet[4800..]));
    play(BackingCommand::Stop);
    assert!(rms(&play(BackingCommand::Volume(1.0))) < 0.001, "stopped, not only turned down");

    let (begin, end) = (song.downbeats[0] as f32 / SR, *song.downbeats.last().unwrap() as f32 / SR);
    let run = session.run(&song.audio, &[take(begin - 0.5), take(end + 0.1)], 1.0);
    let (slot, ..) = took(&run).expect("a loop");
    play(BackingCommand::Volume(1.0));
    let both = play(BackingCommand::Play(Some(0)));
    let without: Vec<f32> = (4800..40_000).map(|i| both[i] - song.audio[start + i]).collect();
    println!("   loop and song {:.4}, without the song {:.4}", rms(&both[4800..40_000]), rms(&without));
    assert!(rms(&without) > 0.01, "the loop sounds under the song");
    let alone = play(BackingCommand::Stop);
    assert!(rms(&alone[4800..]) > 0.01, "and goes on without it");
    assert_eq!(session.guitar.loop_state().playing, Some(slot));
    play(BackingCommand::Load(None));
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

/// The switch decides whether the guitar is heard, and over a known loudspeaker it never is.
#[test]
fn the_guitar_is_heard_only_with_the_switch_on_and_never_over_the_speaker() {
    let tone = sine(440.0, 0.5, 0.3);
    let mut wrong = Vec::new();
    for (connected, monitor, heard) in [
        (Some(true), 0.0, false),
        (Some(true), 1.0, true),
        (Some(false), 0.0, false),
        (Some(false), 1.0, false),
        (None, 0.0, false),
        (None, 1.0, true),
    ] {
        let params = Params::default();
        params.set("monitor", monitor);
        let session = Session::start(params, 4.0);
        let plugged = Tap { at_s: 0.1, command: Command::Headphones { connected } };
        session.run(&vec![0.0; (0.2 * SR) as usize], &[plugged], 0.0);
        let level = rms(&session.run(&tone, &[], 0.0).left()[(0.2 * SR) as usize..]);
        println!("headphones {connected:?}, switch {monitor}: {level:.4}");
        if (level > 0.02) != heard || (!heard && level > 1e-3) {
            wrong.push((connected, monitor, level));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// How far each sample is from what the two before it say of a tone of `hz`: next to nothing, but for clicks.
fn clicks_in(v: &[f32], hz: f32) -> f32 {
    let c = 2.0 * (std::f32::consts::TAU * hz / SR).cos();
    v.windows(3).map(|s| (s[2] - c * s[1] + s[0]).abs()).fold(0.0, f32::max)
}

/// A tone is played live from the first sample on, recorded, looped, layered over by the guitar, changed to another
/// part, stopped, and made faster: at no moment does the sound jump.
#[test]
fn a_steady_tone_never_clicks() {
    const HZ: f32 = 220.0;
    const CLICK: f32 = 0.004;
    // It begins and ends softly: a hard edge would be a click of its own.
    let tone = |s: f32| {
        let (n, soft) = ((s * SR) as usize, 0.05 * SR);
        let phase = |i: usize| std::f64::consts::TAU * HZ as f64 * i as f64 / SR as f64;
        let level = |i: usize| 0.3 * (i.min(n - i) as f32 / soft).min(1.0);
        (0..n).map(|i| level(i) * phase(i).sin() as f32).collect::<Vec<_>>()
    };
    let mut clicked = tone(1.0);
    let clean = clicks_in(&clicked, HZ);
    clicked[20_000..].iter_mut().for_each(|v| *v *= 0.95);
    let found = clicks_in(&clicked, HZ);
    assert!(clean < CLICK / 10.0 && found > CLICK, "the measure: {clean} without, {found} with a click");

    let params = Params::default();
    for (knob, value) in [("monitor", 1.0), ("effects", 0.0), ("output_gain_db", -6.0)] {
        params.set(knob, value);
    }
    let session = Session::start(params, 4.0);
    let play = |at_s: f32, slot| tap(at_s, LoopAction::Play, Some(slot));
    let headphones = Tap { at_s: 0.0, command: Command::Headphones { connected: Some(true) } };
    let tempo = Tap { at_s: 0.0, command: Command::Tempo { bpm: 120.0, beats_per_bar: 4 } };
    let mut wrong = Vec::new();
    let mut check = |what: &str, left: &[f32], loud: bool| {
        let worst = clicks_in(left, HZ);
        println!("{what}: {worst:.5}, rms {:.3}", rms(left));
        if worst >= CLICK || (loud && rms(left) < 0.02) {
            wrong.push(format!("{what}: a jump of {worst}, rms {}", rms(left)));
        }
    };
    check("start", &session.run(&tone(3.0), &[headphones, tempo], 1.0).left(), true);
    for part in ["Verse", "Chorus"] {
        let record = |at_s| tap(at_s, LoopAction::Record, Some(part));
        let run = session.run(&tone(9.0), &[record(0.1), record(6.0)], 5.0);
        // Counting in clicks, for a bar.
        check(part, &run.left()[(2.2 * SR) as usize..], true);
        check("stop", &session.run(&[], &[tap(0.5, LoopAction::Stop, None)], 2.0).left(), false);
    }
    let st = session.guitar.loop_state();
    assert!(st.slot_bars[1] > 0 && st.slot_bars[2] > 0, "{st:?}");
    check("parts", &session.run(&[], &[play(0.1, "Verse"), play(3.0, "Chorus")], 12.0).left(), true);
    check("stop", &session.run(&[], &[tap(0.5, LoopAction::Stop, None)], 2.0).left(), false);
    for bpm in [140.0, 90.0] {
        let run = session.run(&[], &[Tap { at_s: 0.1, command: Command::Retime { bpm } }], 3.0);
        assert!(run.events.iter().any(|(_, e)| *e == LoopStatus::Retimed { bpm }), "{:?}", run.events);
        check("another tempo", &session.run(&[], &[play(0.1, "Verse"), play(3.0, "Chorus")], 12.0).left(), true);
        check("stop", &session.run(&[], &[tap(0.5, LoopAction::Stop, None)], 2.0).left(), false);
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The parts play faster, the click with them, and back at the recorded tempo they are what was recorded.
#[test]
fn recorded_parts_play_at_another_tempo_and_go_back() {
    let session = Session::start(Params::default(), 4.0);
    let verse = Player { repeats: 3, ..Player::default() }.play();
    let (first, last) = (verse.downbeats[0] as f32 / SR, *verse.downbeats.last().unwrap() as f32 / SR);
    let run = session.run(&verse.audio, &[take(first - 0.5), take(last + 0.1)], 1.0);
    let (slot, bars, recorded, _) = took(&run).expect("the verse");
    let retime = |bpm: f32| {
        let run = session.run(&[], &[Tap { at_s: 0.05, command: Command::Retime { bpm } }], 3.0);
        run.events.into_iter().map(|(_, e)| e).collect::<Vec<_>>()
    };
    let refused = retime(120.0);
    assert!(refused.iter().any(|e| matches!(e, LoopStatus::Refused { .. })), "while it plays: {refused:?}");
    session.run(&[], &[tap(0.05, LoopAction::Stop, None)], 2.0);

    let dir = std::env::temp_dir().join(format!("guitar_pal_retime_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let export = |name: &str| {
        let path = dir.join(name);
        let done = session.guitar.export_wav(Export::Part(slot), path.clone());
        session.run(&vec![0.0; SR as usize], &[], 1.0);
        done.recv_timeout(std::time::Duration::from_secs(20)).unwrap().unwrap();
        guitar_pal::song::read_wav(&path).unwrap().1
    };
    let original = export("original.wav");
    let refused = retime(2.5 * recorded);
    assert!(refused.iter().any(|e| matches!(e, LoopStatus::Refused { why, .. } if why == "range")), "{refused:?}");

    let events = retime(120.0);
    assert!(events.contains(&LoopStatus::Retimed { bpm: 120.0 }), "{events:?}");
    let st = session.guitar.loop_state();
    assert_eq!((st.bpm, st.click_bpm, st.slot_bars[slot]), (120.0, 120.0, bars));
    let faster = export("faster.wav");
    assert_eq!(faster.len(), 2 * (bars as f32 * 2.0 * SR) as usize);
    assert!((rms(&faster) / rms(&original) - 1.0).abs() < 0.15, "{} was {}", rms(&faster), rms(&original));

    let events = retime(recorded.round());
    assert!(events.contains(&LoopStatus::Retimed { bpm: recorded }), "{events:?}");
    let back = export("back.wav");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(back.len(), original.len());
    let off = back.iter().zip(&original).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(off < 1e-3, "not what was recorded: {off}");
}
