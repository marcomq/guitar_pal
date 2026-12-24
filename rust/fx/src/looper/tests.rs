use super::*;

const RATE: f32 = 8_000.0;
/// 120 BPM in 4/4 at 8 kHz: 16 000 frames a bar.
const BAR: usize = 16_000;

#[derive(Default)]
struct Collect {
    events: Vec<(u64, LoopEvent)>,
    freed: usize,
    now: u64,
    exported: Option<(usize, Box<[f32]>, u64)>,
    captured: Option<(u64, Box<[f32]>)>,
}

impl Sink for Collect {
    fn event(&mut self, e: LoopEvent) {
        self.events.push((self.now, e));
    }
    fn free(&mut self, _: Box<[f32]>) {
        self.freed += 1;
    }
    fn exported(&mut self, slot: usize, audio: Box<[f32]>, frames: u64, _revision: u64) {
        self.exported = Some((slot, audio, frames));
    }
    fn captured(&mut self, from: u64, audio: Box<[f32]>) {
        self.captured = Some((from, audio));
    }
}

#[test]
fn a_capture_copies_the_ring_once_it_is_played() {
    let (mut l, mut c) = looper();
    run_in(&mut l, &mut c, 3000, 256, ramp);
    l.command(LoopCommand::Capture { from: 1000, into: vec![0.0; 2 * 4000].into() }, &mut c);
    run_in(&mut l, &mut c, 1000, 256, ramp);
    assert!(c.captured.is_none(), "not all of it is played yet");
    run_in(&mut l, &mut c, 2100, 256, ramp);
    let (from, pcm) = c.captured.take().expect("the capture");
    assert_eq!(from, 1000);
    assert!(pcm.chunks(2).enumerate().all(|(i, f)| f[0] == ramp(1000 + i as u64) && f[1] == f[0]));
}

#[test]
fn done_on_the_grid_drops_the_quiet_bar_and_trim_keeps_the_original_audio() {
    let (mut l, mut c) = looper();
    l.command(LoopCommand::Record { slot: 0, buffer: slot_buffer(RATE, 120.0, 4, DEFAULT_TAKE_S) }, &mut c);
    run_in(&mut l, &mut c, 18 * BAR, 256, |frame| {
        if frame < (2 * BAR) as u64 {
            0.25
        } else if frame < (17 * BAR) as u64 {
            0.5
        } else {
            0.0
        }
    });
    l.command(LoopCommand::FinishTake { slot: 0 }, &mut c);
    run_in(&mut l, &mut c, 256, 256, |_| 0.0);
    assert_eq!(l.state().snapshot().slot_bars[0], 16);
    assert!(events(&c).contains(&LoopEvent::GridTake {
        slot: 0,
        bars: 16,
        bpm: 120.0,
        start: 0,
        available: 17,
        suggested: 16,
    }));

    l.command(LoopCommand::TrimRecorded { slot: 0, start: 1, end: 2 }, &mut c);
    l.command(LoopCommand::Export { slot: 0, into: slot_buffer(RATE, 120.0, 4, DEFAULT_TAKE_S) }, &mut c);
    run_in(&mut l, &mut c, 2048, 256, |_| 0.0);
    assert_eq!(l.state().snapshot().slot_bars[0], 1);
    assert_eq!(c.exported.take().unwrap().1[0], 0.5);

    l.command(LoopCommand::TrimRecorded { slot: 0, start: 0, end: 16 }, &mut c);
    run_in(&mut l, &mut c, 256, 256, |_| 0.0);
    assert_eq!(l.state().snapshot().slot_bars[0], 16);
}

#[test]
fn a_placed_loop_plays_on_where_it_was_played() {
    let mut l = Looper::new(RATE);
    let mut c = Collect::default();
    run_in(&mut l, &mut c, 3 * BAR, 256, |_| 0.0);
    // 2 bars at 120 BPM that began 2.5 bars ago; with a 100 BPM bar of 19 200 frames the loop is 2 such bars.
    let bar = 19_200;
    let audio: Vec<f32> = (0..2 * (2 * bar + 40)).map(|k| ramp((k / 2) as u64)).collect();
    let anchor = l.now - (5 * bar / 2) as u64;
    l.command(
        LoopCommand::Place { slot: 3, audio: audio.into(), bars: 2, tempo: Some((100.0, 4)), anchor, adjust: false },
        &mut c,
    );
    let out = run(&mut l, &mut c, 1000, |_| 0.0);
    assert!(events(&c).contains(&LoopEvent::Tempo { bpm: 100.0, beats_per_bar: 4 }), "{:?}", events(&c));
    assert!(events(&c).contains(&LoopEvent::Playing { slot: 3 }));
    let entry = (ENTRY_S * RATE) as usize;
    for (k, &v) in out.iter().enumerate().skip(entry) {
        assert_eq!(v, ramp((bar / 2 + k) as u64), "frame {k}: half a bar into its second pass");
    }
    let st = l.state().snapshot();
    assert_eq!((st.playing, st.bar, st.bars, st.slot_bars[3]), (Some(3), 0, 2, 2));
    let other = vec![0.0; 2 * 2 * bar].into();
    l.command(
        LoopCommand::Place { slot: 4, audio: other, bars: 1, tempo: Some((90.0, 4)), anchor: l.now, adjust: false },
        &mut c,
    );
    assert_eq!(c.events.last().map(|e| e.1), Some(LoopEvent::Refused { slot: Some(4), why: Refusal::Tempo }));
}

#[test]
fn a_song_plays_its_parts_in_turn_and_again_from_the_chosen_one() {
    let (mut l, mut c) = looper();
    for (slot, bars, level) in [(0, 1, 0.1), (1, 2, 0.2), (2, 1, 0.3)] {
        let audio = vec![level; 2 * (bars * BAR + 40)].into();
        l.command(LoopCommand::Load { slot, audio, bars: bars as u32 }, &mut c);
    }
    let mut parts = [(0, 0); SONG_PARTS];
    parts[..3].copy_from_slice(&[(0, 1), (1, 2), (2, 2)]);
    l.command(LoopCommand::Song { parts, len: 3, again: 1 }, &mut c);
    let out = run_in(&mut l, &mut c, 20 * BAR, 256, |_| 0.0);
    let level_in_bar = |b: usize| (out[b * BAR + BAR / 2] * 10.0).round() as i32;
    let bars: Vec<i32> = (0..20).map(level_in_bar).collect();
    // Intro once, verse 2×2 bars, chorus 2×1, then verse and chorus again without the intro.
    assert_eq!(bars, [1, 2, 2, 2, 2, 3, 3, 2, 2, 2, 2, 3, 3, 2, 2, 2, 2, 3, 3, 2]);
    assert_eq!(l.state().snapshot().song_part, Some(1));
    l.command(LoopCommand::Stop, &mut c);
    assert_eq!(l.state().snapshot().song_part, Some(1), "published on the next callback");
    run(&mut l, &mut c, 1, |_| 0.0);
    assert_eq!(l.state().snapshot().song_part, None);
}

fn looper() -> (Looper, Collect) {
    let mut l = Looper::new(RATE);
    let mut c = Collect::default();
    l.command(LoopCommand::Tempo { bpm: 120.0, beats_per_bar: 4 }, &mut c);
    (l, c)
}

fn buffer() -> Box<[f32]> {
    slot_buffer(RATE, 120.0, 4, DEFAULT_TAKE_S)
}

/// Feeds `frames` of `input(frame)` one frame at a time, so every event carries its exact frame.
fn run(l: &mut Looper, c: &mut Collect, frames: usize, input: impl Fn(u64) -> f32) -> Vec<f32> {
    run_in(l, c, frames, 1, input)
}

fn run_in(l: &mut Looper, c: &mut Collect, frames: usize, block: usize, input: impl Fn(u64) -> f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames);
    let mut done = 0;
    while done < frames {
        let n = block.min(frames - done);
        let mut left: Vec<f32> = (0..n).map(|i| input(l.now + i as u64)).collect();
        let mut right = left.clone();
        c.now = l.now;
        let mut clicks = vec![0.0; n];
        l.process(&mut left, &mut right, &mut clicks, c);
        out.extend(left.iter().zip(&clicks).map(|(l, c)| l + c));
        done += n;
    }
    c.now = l.now;
    out
}

fn ramp(f: u64) -> f32 {
    (f % 1000) as f32 / 1000.0
}

fn events(c: &Collect) -> Vec<LoopEvent> {
    c.events.iter().map(|e| e.1).collect()
}

#[test]
fn four_bars_after_a_count_in_play_back_exactly() {
    let (mut l, mut c) = looper();
    l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
    run_in(&mut l, &mut c, 4 * BAR + 1, 256, ramp);
    assert!(events(&c).contains(&LoopEvent::Recording { slot: 1 }));
    l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
    run_in(&mut l, &mut c, BAR - 1, 256, ramp);

    // Silence in from here: what comes out is the take, which began after a bar of count-in.
    let out = run_in(&mut l, &mut c, 8 * BAR, 256, |_| 0.0);
    assert!(events(&c).contains(&LoopEvent::Recorded { slot: 1, bars: 4 }), "{:?}", events(&c));
    assert_eq!(c.freed, 1);
    let take_start = BAR as u64;
    let entry = (ENTRY_S * RATE) as usize;
    let seam = (SEAM_S * RATE) as usize;
    for (k, &v) in out.iter().enumerate() {
        let i = k % (4 * BAR);
        let skip = if k < 4 * BAR { i < entry } else { i < seam };
        if !skip {
            assert_eq!(v, ramp(take_start + i as u64), "frame {k} of the playback");
        }
    }
}

#[test]
fn a_queued_slot_takes_over_on_the_next_bar_line() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 0, 4, |_| 0.5);
    record_while_stopped(&mut l, &mut c, 1, 8);
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    run(&mut l, &mut c, BAR + 100, |_| 0.0);
    l.command(LoopCommand::Play { slot: 1, switch: Switch::NextBar }, &mut c);
    let queued_at = l.now;
    run(&mut l, &mut c, 2 * BAR, |_| 0.0);
    let switched =
        c.events.iter().find(|e| e.1 == LoopEvent::Playing { slot: 1 } && e.0 > queued_at).map(|e| e.0).unwrap();
    let origin = l.origin.unwrap();
    assert!(switched > queued_at && (switched - origin) % BAR as u64 == 0, "{switched} {origin}");
    assert_eq!(switched - origin, 2 * BAR as u64);
}

#[test]
fn loop_end_waits_for_the_loop_and_slots_of_different_length_alternate() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 0, 4, |_| 0.5);
    record_while_stopped(&mut l, &mut c, 1, 8);
    l.command(LoopCommand::Play { slot: 1, switch: Switch::LoopEnd }, &mut c);
    let start = l.now;
    run(&mut l, &mut c, BAR, |_| 0.0);
    l.command(LoopCommand::Play { slot: 0, switch: Switch::LoopEnd }, &mut c);
    run(&mut l, &mut c, 9 * BAR, |_| 0.0);
    l.command(LoopCommand::Play { slot: 1, switch: Switch::LoopEnd }, &mut c);
    run(&mut l, &mut c, 5 * BAR, |_| 0.0);
    let at: Vec<u64> = c
        .events
        .iter()
        .filter(|e| matches!(e.1, LoopEvent::Playing { .. }) && e.0 >= start)
        .map(|e| e.0 - start)
        .collect();
    assert_eq!(at, [0, 8 * BAR as u64, 12 * BAR as u64]);
}

#[test]
fn stop_is_at_once_and_fades_out() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 2, 2, |_| 0.5);
    run(&mut l, &mut c, BAR / 2, |_| 0.0);
    let at = l.now;
    l.command(LoopCommand::Stop, &mut c);
    assert_eq!(c.events.last().map(|e| e.1), Some(LoopEvent::Stopped));
    let out = run(&mut l, &mut c, BAR, |_| 0.0);
    assert!(!l.state().snapshot().running);
    let seam = (SEAM_S * RATE) as usize;
    assert!(out[2 * seam..].iter().all(|&v| v == 0.0), "{at}");

    let mut c = Collect::default();
    l.command(LoopCommand::Record { slot: 3, buffer: buffer() }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    l.command(LoopCommand::Stop, &mut c);
    assert_eq!(events(&c), [LoopEvent::CountIn { slot: 3 }, LoopEvent::Stopped]);
    assert_eq!(c.freed, 1);
}

#[test]
fn clearing_the_playing_part_stops_and_frees_it_after_the_fade() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 1, 2, |_| 0.5);
    run(&mut l, &mut c, BAR / 3, |_| 0.0);
    l.command(LoopCommand::Clear { slot: 1 }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Stopped));
    let out = run(&mut l, &mut c, BAR / 4, |_| 0.0);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Cleared { slot: 1 }));
    assert_eq!(l.slots[1].len, 0);
    let seam = (SEAM_S * RATE) as usize;
    assert!(out[2 * seam..].iter().all(|&v| v == 0.0));
}

#[test]
fn clearing_the_playing_part_lets_another_take_finish() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 0, 2, |_| 0.5);
    l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
    run(&mut l, &mut c, BAR + 10, |_| 0.25);
    l.command(LoopCommand::Clear { slot: 0 }, &mut c);
    assert!(l.state().snapshot().running || l.origin.is_some());
    l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
    run(&mut l, &mut c, 2 * BAR, |_| 0.0);
    assert!(events(&c).contains(&LoopEvent::Recorded { slot: 1, bars: 1 }), "{:?}", events(&c));
    assert_eq!(l.slots[0].len, 0);
}

#[test]
fn every_pending_clear_completes_and_its_slot_is_closed_meanwhile() {
    let (mut l, mut c) = looper();
    for slot in [0, 1] {
        l.command(LoopCommand::Load { slot, audio: vec![0.5; 2 * (BAR + 40)].into(), bars: 1 }, &mut c);
    }
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    l.command(LoopCommand::Clear { slot: 0 }, &mut c);
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Empty }));
    l.command(LoopCommand::Export { slot: 0, into: buffer() }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Empty }));
    l.command(LoopCommand::Play { slot: 1, switch: Switch::NextBar }, &mut c);
    l.command(LoopCommand::Clear { slot: 1 }, &mut c);
    run(&mut l, &mut c, BAR / 4, |_| 0.0);
    let ev = events(&c);
    assert!(ev.contains(&LoopEvent::Cleared { slot: 0 }) && ev.contains(&LoopEvent::Cleared { slot: 1 }), "{ev:?}");
}

#[test]
fn a_short_placement_changes_nothing() {
    let (mut l, mut c) = looper();
    l.command(LoopCommand::Load { slot: 2, audio: vec![0.5; 2 * (BAR + 40)].into(), bars: 1 }, &mut c);
    l.command(LoopCommand::Play { slot: 2, switch: Switch::NextBar }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    let short = vec![0.0; 2 * BAR].into();
    l.command(LoopCommand::Place { slot: 2, audio: short, bars: 2, tempo: None, anchor: l.now, adjust: false }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(2), why: Refusal::Slot }));
    assert_eq!((l.voice.map(|v| v.slot), l.slots[2].len), (Some(2), BAR as u64));
}

#[test]
fn over_the_loudspeaker_nothing_records_while_a_loop_plays() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 0, 2, |_| 0.5);
    l.set_headphones(None);
    l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
    assert_eq!(c.events.last().unwrap().1, LoopEvent::Refused { slot: Some(1), why: Refusal::Busy });
    l.set_headphones(Some(true));
    l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
    run(&mut l, &mut c, 2 * BAR, |_| 0.0);
    assert_eq!(l.state().snapshot().recording, Some(1));
    assert_eq!(l.state().snapshot().playing, Some(0));
}

#[test]
fn the_loops_keep_their_tempo_and_the_metronome_can_leave_it_until_one_plays() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 0, 2, |_| 0.5);
    l.command(LoopCommand::Reset, &mut c);
    l.command(LoopCommand::Tempo { bpm: 90.0, beats_per_bar: 3 }, &mut c);
    assert_eq!(c.events.last().unwrap().1, LoopEvent::Tempo { bpm: 90.0, beats_per_bar: 3 });
    record(&mut l, &mut c, 0, 1, |_| 0.5);
    l.command(LoopCommand::Stop, &mut c);
    run(&mut l, &mut c, 2 * BAR, |_| 0.0);
    let tempi = |l: &Looper| (l.state().snapshot().bpm, l.state().snapshot().click_bpm);
    l.command(LoopCommand::Metronome(true), &mut c);
    l.command(LoopCommand::Tempo { bpm: 60.0, beats_per_bar: 4 }, &mut c);
    let out = run(&mut l, &mut c, 3 * RATE as usize, |_| 0.0);
    assert_eq!(tempi(&l), (90.0, 60.0));
    let at = clicks(&out);
    assert!(at.windows(2).all(|w| w[1] - w[0] == RATE as usize) && at.len() >= 2, "{at:?}");
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    assert_eq!(tempi(&l), (90.0, 90.0));
    l.command(LoopCommand::Tempo { bpm: 100.0, beats_per_bar: 4 }, &mut c);
    assert_eq!(c.events.last().unwrap().1, LoopEvent::Refused { slot: None, why: Refusal::Tempo });
}

#[test]
fn an_exported_loop_loads_back_and_plays_the_same() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 0, 2, ramp);
    run(&mut l, &mut c, 100, |_| 0.0);
    l.command(LoopCommand::Export { slot: 0, into: buffer() }, &mut c);
    l.command(LoopCommand::Export { slot: 0, into: buffer() }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Busy }), "{:?}", events(&c));
    run_in(&mut l, &mut c, 4 * BAR, 256, |_| 0.0);
    let (slot, audio, frames) = c.exported.take().unwrap_or_else(|| panic!("{:?}", events(&c)));
    let seam = (SEAM_S * RATE) as u64;
    assert_eq!((slot, frames), (0, 2 * BAR as u64 + seam));
    let original = l.slots[0].buffer.as_ref().unwrap()[..2 * frames as usize].to_vec();
    assert_eq!(&audio[..2 * frames as usize], &original[..]);

    l.command(LoopCommand::Reset, &mut c);
    let audio: Box<[f32]> = audio[..2 * frames as usize].into();
    l.command(LoopCommand::Load { slot: 3, audio, bars: 2 }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Loaded { slot: 3, bars: 2 }));
    l.command(LoopCommand::Play { slot: 3, switch: Switch::NextBar }, &mut c);
    let out = run(&mut l, &mut c, 2 * BAR, |_| 0.0);
    let entry = (ENTRY_S * RATE) as usize;
    for (k, &v) in out.iter().enumerate().skip(entry) {
        assert_eq!(v, original[2 * k], "frame {k}");
    }
}

/// Records `bars` into `slot` from wherever the looper is, and lets it start playing.
fn record(l: &mut Looper, c: &mut Collect, slot: usize, bars: usize, input: fn(u64) -> f32) {
    let bar = l.clock.samples_per_bar() as usize;
    l.command(
        LoopCommand::Record { slot, buffer: slot_buffer(RATE, l.clock.bpm, l.clock.beats_per_bar, DEFAULT_TAKE_S) },
        c,
    );
    let until_start = l.take.unwrap().start - l.now;
    run(l, c, until_start as usize + (bars - 1) * bar + 1, input);
    l.command(LoopCommand::Record { slot, buffer: buffer() }, c);
    run(l, c, bar, input);
}

fn record_while_stopped(l: &mut Looper, c: &mut Collect, slot: usize, bars: usize) {
    l.command(LoopCommand::Stop, c);
    run(l, c, BAR, |_| 0.0);
    record(l, c, slot, bars, |_| 0.25);
    l.command(LoopCommand::Stop, c);
    run(l, c, BAR, |_| 0.0);
}

fn place(slot: usize, bars: usize, bar: usize, level: f32, bpm: f32, anchor: u64, adjust: bool) -> LoopCommand {
    let audio = vec![level; 2 * (bars * bar + 40)].into();
    LoopCommand::Place { slot, audio, bars: bars as u32, tempo: Some((bpm, 4)), anchor, adjust }
}

/// The level a playing slot of constant samples has now, past the fade-in.
fn level(l: &mut Looper, c: &mut Collect) -> f32 {
    *run(l, c, 100, |_| 0.0).last().unwrap()
}

#[test]
fn a_part_plays_at_its_volume_and_glides_to_a_new_one() {
    let (mut l, mut c) = looper();
    l.command(place(0, 1, BAR, 0.5, 120.0, 0, false), &mut c);
    assert_eq!(level(&mut l, &mut c), 0.5);
    l.command(LoopCommand::Volume { slot: 0, gain: 0.5 }, &mut c);
    let out = run(&mut l, &mut c, BAR / 4, |_| 0.0);
    let jump = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.01, "no click: {jump}");
    assert!((level(&mut l, &mut c) - 0.25).abs() < 1e-4);
    for bad in [f32::NAN, f32::INFINITY] {
        l.command(LoopCommand::Volume { slot: 0, gain: bad }, &mut c);
    }
    l.command(LoopCommand::Volume { slot: SLOTS, gain: 1.0 }, &mut c);
    assert_eq!(l.state().snapshot().slot_gain[0], 0.5);
    l.command(LoopCommand::Volume { slot: 0, gain: 9.0 }, &mut c);
    run(&mut l, &mut c, 1, |_| 0.0);
    assert_eq!(l.state().snapshot().slot_gain[0], MAX_GAIN);
}

#[test]
fn the_volume_stays_with_the_part_through_retake_delete_and_undo() {
    let (mut l, mut c) = looper();
    l.command(place(0, 1, BAR, 0.5, 120.0, 0, false), &mut c);
    l.command(LoopCommand::Volume { slot: 0, gain: 0.5 }, &mut c);
    let now = l.now;
    l.command(place(0, 1, BAR, 0.25, 120.0, now, false), &mut c);
    run(&mut l, &mut c, BAR / 4, |_| 0.0);
    assert_eq!(l.state().snapshot().slot_gain[0], 0.5, "a retake");
    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    run(&mut l, &mut c, BAR / 4, |_| 0.0);
    l.command(LoopCommand::Undo { slot: 0 }, &mut c);
    run(&mut l, &mut c, 1, |_| 0.0);
    assert_eq!(l.state().snapshot().slot_gain[0], 0.5, "undone");
    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    run(&mut l, &mut c, BAR / 4, |_| 0.0);
    let now = l.now;
    l.command(place(0, 1, BAR, 0.25, 120.0, now, false), &mut c);
    assert_eq!(level(&mut l, &mut c), 0.25, "a new part");

    l.command(LoopCommand::Volume { slot: 0, gain: 0.5 }, &mut c);
    l.command(LoopCommand::Stop, &mut c);
    run(&mut l, &mut c, BAR / 4, |_| 0.0);
    l.command(LoopCommand::Clear { slot: 0 }, &mut c);
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    run(&mut l, &mut c, 1, |_| 0.0);
    assert_eq!(l.state().snapshot().slot_gain[0], 0.5, "a retake by count-in");
}

#[test]
fn a_part_recorded_while_the_deleted_one_fades_is_a_new_one() {
    let (mut l, mut c) = looper();
    l.command(place(0, 1, BAR, 0.5, 120.0, 0, false), &mut c);
    l.command(LoopCommand::Volume { slot: 0, gain: 0.5 }, &mut c);
    run(&mut l, &mut c, 1_000, |_| 0.0);
    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    let now = l.now;
    l.command(place(0, 1, BAR, 0.25, 120.0, now, false), &mut c);
    assert_eq!(level(&mut l, &mut c), 0.25, "at its own volume");
    assert_eq!((l.state().snapshot().undo, c.freed), (None, 1), "the deleted part is not its past");
}

#[test]
fn another_cut_of_the_first_take_fits_beside_a_newer_part() {
    let (mut l, mut c) = looper();
    l.command(place(0, 2, BAR, 0.5, 120.0, 0, false), &mut c);
    l.command(LoopCommand::Load { slot: 1, audio: vec![0.1; 2 * (BAR + 40)].into(), bars: 1 }, &mut c);
    l.command(place(0, 1, BAR, 0.25, 120.0, 0, true), &mut c);
    assert_eq!(level(&mut l, &mut c), 0.25);
    l.command(place(0, 1, BAR, 0.75, 130.0, 0, true), &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Tempo }));
}

/// The input arrives later than the grid: the end of the last bar is still missing when the take ends.
#[test]
fn a_last_bar_played_only_at_its_end_is_not_dropped_as_quiet() {
    let (mut l, mut c) = looper();
    l.set_offset_ms(100.0);
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    let playing = |f: u64| if f < (2 * BAR) as u64 || f >= (3 * BAR) as u64 { 0.5 } else { 0.0 };
    run_in(&mut l, &mut c, 3 * BAR - 100, 64, playing);
    l.command(LoopCommand::FinishTake { slot: 0 }, &mut c);
    run_in(&mut l, &mut c, 2_000, 64, playing);
    let take = events(&c).into_iter().find(|e| matches!(e, LoopEvent::GridTake { .. }));
    assert!(matches!(take, Some(LoopEvent::GridTake { bars: 2, available: 2, suggested: 2, .. })), "{take:?}");
    assert_eq!(l.state().snapshot().slot_bars[0], 2);
}

#[test]
fn a_fade_out_falls_evenly_and_ends_early_for_the_next_sound() {
    let (mut l, mut c) = looper();
    l.command(place(0, 1, BAR, 0.5, 120.0, 0, false), &mut c);
    run(&mut l, &mut c, 1_000, |_| 0.0);
    l.command(LoopCommand::FadeOut { seconds: 2.0 }, &mut c);
    let out = run(&mut l, &mut c, 8_000, |_| 0.0);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Stopped));
    assert!((out[4_000] - 0.375).abs() < 0.01 && (out[7_999] - 0.25).abs() < 0.01, "{} {}", out[4_000], out[7_999]);
    // Another stop cuts it short, without a jump.
    l.command(LoopCommand::Stop, &mut c);
    let end = run(&mut l, &mut c, 200, |_| 0.0);
    assert!((end[0] - 0.25).abs() < 0.02 && end[60] == 0.0, "{} {}", end[0], end[60]);

    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    run(&mut l, &mut c, 1_000, |_| 0.0);
    l.command(LoopCommand::FadeOut { seconds: 2.0 }, &mut c);
    run(&mut l, &mut c, 8_000, |_| 0.0);
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    assert_eq!(level(&mut l, &mut c), 0.5, "only the new one sounds");
    l.command(LoopCommand::FadeOut { seconds: 2.0 }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    run(&mut l, &mut c, 200, |_| 0.0);
    assert_eq!(l.state().snapshot().slot_bars[0], 0, "a delete does not wait for the fade");

    l.command(place(0, 1, BAR, 0.5, 120.0, 0, false), &mut c);
    run(&mut l, &mut c, 1_000, |_| 0.0);
    l.command(LoopCommand::FadeOut { seconds: 2.0 }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    let audio = vec![0.25; 2 * (BAR + 40)].into();
    l.command(LoopCommand::Place { slot: 1, audio, bars: 1, tempo: None, anchor: 0, adjust: false }, &mut c);
    let out = run(&mut l, &mut c, 1_000, |_| 0.0);
    assert!((out[999] - 0.25).abs() < 0.01, "only the loaded one sounds, not {}", out[999]);
}

#[test]
fn undo_brings_a_deleted_part_back_stopped() {
    let (mut l, mut c) = looper();
    record(&mut l, &mut c, 1, 2, |_| 0.5);
    run(&mut l, &mut c, BAR / 3, |_| 0.0);
    assert_eq!(l.state().snapshot().undo, None);
    let freed = c.freed;
    l.command(LoopCommand::Delete { slot: 1 }, &mut c);
    run(&mut l, &mut c, BAR / 4, |_| 0.0);
    let st = l.state().snapshot();
    assert_eq!((st.undo, st.slot_bars[1], c.freed), (Some(1), 0, freed));

    l.command(LoopCommand::Undo { slot: 1 }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Restored { slot: 1, bars: 2 }));
    assert_eq!(level(&mut l, &mut c), 0.0, "it stays stopped");
    let st = l.state().snapshot();
    assert_eq!((st.undo, st.slot_bars[1], st.running), (None, 2, false));
    l.command(LoopCommand::Play { slot: 1, switch: Switch::NextBar }, &mut c);
    assert_eq!(level(&mut l, &mut c), 0.5);
    l.command(LoopCommand::Undo { slot: 1 }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(1), why: Refusal::Empty }));
}

#[test]
fn undo_swaps_a_retake_with_the_loop_before_it_and_its_tempo() {
    let (mut l, mut c) = looper();
    l.command(place(0, 2, BAR, 0.25, 120.0, 0, false), &mut c);
    run(&mut l, &mut c, BAR / 2, |_| 0.0);
    // The retake at 100 BPM, then another length of it: still the first loop is what comes back.
    let now = l.now;
    l.command(place(0, 2, 19_200, 0.5, 100.0, now, false), &mut c);
    l.command(place(0, 1, 19_200, 0.75, 100.0, now, true), &mut c);
    assert_eq!(level(&mut l, &mut c), 0.75);
    for (want, bpm, bars) in [(0.25, 120.0, 2), (0.75, 100.0, 1), (0.25, 120.0, 2)] {
        l.command(LoopCommand::Undo { slot: 0 }, &mut c);
        assert_eq!(level(&mut l, &mut c), want, "it plays on");
        let st = l.state().snapshot();
        assert_eq!((st.bpm, st.slot_bars[0], st.playing, st.undo), (bpm, bars, Some(0), Some(0)));
    }
    assert_eq!(c.freed, 1, "only the first cut of the retake is let go");
}

#[test]
fn undo_after_a_trim_gives_the_range_back() {
    let (mut l, mut c) = looper();
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    run_in(&mut l, &mut c, 4 * BAR + BAR / 2, 256, |_| 0.5);
    l.command(LoopCommand::FinishTake { slot: 0 }, &mut c);
    run_in(&mut l, &mut c, BAR, 256, |_| 0.5);
    let whole = l.state().snapshot().slot_bars[0];
    l.command(LoopCommand::TrimRecorded { slot: 0, start: 1, end: 2 }, &mut c);
    l.command(LoopCommand::TrimRecorded { slot: 0, start: 1, end: 3 }, &mut c);
    assert_eq!(whole, 4);
    for bars in [1, 2] {
        l.command(LoopCommand::Undo { slot: 0 }, &mut c);
        run(&mut l, &mut c, 1, |_| 0.0);
        assert_eq!((l.state().snapshot().slot_bars[0], l.slots[0].start), (bars, BAR as u64));
    }
}

/// A part from a song has no take any more, but the bars it holds can still be chosen from.
#[test]
fn a_loaded_and_a_retimed_part_can_be_trimmed() {
    let (mut l, mut c) = looper();
    let audio: Vec<f32> = (0..2 * (4 * BAR + 40)).map(|i| (i / (2 * BAR)) as f32 * 0.1).collect();
    l.command(LoopCommand::Load { slot: 0, audio: audio.into(), bars: 4 }, &mut c);
    let range = |l: &mut Looper, c: &mut Collect| {
        run(l, c, 1, |_| 0.0);
        let st = l.state().snapshot();
        (st.slot_start[0], st.slot_bars[0], st.slot_available[0])
    };
    l.command(LoopCommand::TrimRecorded { slot: 0, start: 2, end: 3 }, &mut c);
    assert_eq!(range(&mut l, &mut c), (2, 1, 4));
    assert_eq!(level(&mut l, &mut c), 0.2);
    l.command(LoopCommand::TrimRecorded { slot: 0, start: 1, end: 4 }, &mut c);
    assert_eq!(range(&mut l, &mut c), (1, 3, 4), "wider again");
    l.command(LoopCommand::Undo { slot: 0 }, &mut c);
    assert_eq!(range(&mut l, &mut c), (2, 1, 4));
    l.command(LoopCommand::Stop, &mut c);
    run(&mut l, &mut c, BAR, |_| 0.0);
    let cmd = retime(&l, 150.0, std::array::from_fn(|s| (s == 0).then_some(0.5)));
    l.command(cmd, &mut c);
    assert_eq!(range(&mut l, &mut c), (0, 1, 1), "the bars cut off are gone with the old tempo");
}

#[test]
fn undo_is_not_offered_when_the_old_tempo_no_longer_fits() {
    let (mut l, mut c) = looper();
    l.command(place(0, 1, BAR, 0.25, 120.0, 0, false), &mut c);
    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    let now = l.now;
    l.command(place(1, 1, 19_200, 0.5, 100.0, now, false), &mut c);
    assert_eq!(level(&mut l, &mut c), 0.5);
    assert_eq!(l.state().snapshot().undo, None);
    l.command(LoopCommand::Undo { slot: 0 }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Tempo }));
    l.command(LoopCommand::Delete { slot: 1 }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    assert_eq!(l.state().snapshot().undo, Some(1), "one step back only");
    assert_eq!(c.freed, 1);
}

#[test]
fn a_new_part_and_a_reset_forget_the_deleted_one() {
    let (mut l, mut c) = looper();
    l.command(place(0, 1, BAR, 0.25, 120.0, 0, false), &mut c);
    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    let now = l.now;
    l.command(place(0, 1, BAR, 0.5, 120.0, now, false), &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    assert_eq!((l.state().snapshot().undo, c.freed), (None, 1));

    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    run(&mut l, &mut c, 100, |_| 0.0);
    assert_eq!(l.state().snapshot().undo, Some(0));
    l.command(LoopCommand::Reset, &mut c);
    run(&mut l, &mut c, 1, |_| 0.0);
    assert_eq!((l.state().snapshot().undo, c.freed), (None, 2));
}

/// The count-in recorder empties the slot itself, then records into it.
#[test]
fn a_retake_by_count_in_can_be_undone_even_when_it_was_given_up() {
    for finish in [true, false] {
        let (mut l, mut c) = looper();
        record(&mut l, &mut c, 0, 1, |_| 0.25);
        l.command(LoopCommand::Stop, &mut c);
        run(&mut l, &mut c, 100, |_| 0.0);
        l.command(LoopCommand::Clear { slot: 0 }, &mut c);
        l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
        if finish {
            run(&mut l, &mut c, 2 * BAR + BAR / 2, |_| 0.5);
            l.command(LoopCommand::Stop, &mut c);
            run(&mut l, &mut c, BAR, |_| 0.0);
        } else {
            run(&mut l, &mut c, BAR / 2, |_| 0.5);
            l.command(LoopCommand::Stop, &mut c);
        }
        l.command(LoopCommand::Undo { slot: 0 }, &mut c);
        l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
        assert_eq!(level(&mut l, &mut c), 0.25, "finished: {finish}");
    }
}

#[test]
fn a_new_ring_waits_for_the_running_take_and_then_bounds_a_capture() {
    let (mut l, mut c) = looper();
    let old = l.ring_frames();
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    l.command(LoopCommand::Ring { buffer: ring_buffer(RATE, 60.0) }, &mut c);
    run(&mut l, &mut c, 10, ramp);
    assert_eq!(l.ring_frames(), old, "the take still needs it");
    l.command(LoopCommand::Reset, &mut c);
    run(&mut l, &mut c, 1, ramp);
    assert_eq!(l.ring_frames(), ((60.0 + RING_MARGIN_S) * RATE) as u64);
    let from = l.state().snapshot().frame;
    l.command(LoopCommand::Capture { from, into: vec![0.0; 8].into() }, &mut c);
    run(&mut l, &mut c, 5, ramp);
    let want: Vec<f32> = (from..from + 4).flat_map(|f| [ramp(f); 2]).collect();
    assert_eq!(c.captured.as_ref().map(|(f, pcm)| (*f, pcm.to_vec())), Some((from, want)));
}

fn layer(l: &mut Looper, c: &mut Collect, slot: usize) {
    let bars = l.state().snapshot().slot_bars[slot];
    l.command(LoopCommand::Layer { slot, buffer: layer_buffer(RATE, 120.0, 4, bars) }, c);
}

/// A part of one bar in slot 0, silent, that has just begun to play.
fn silent_bar() -> (Looper, Collect) {
    let (mut l, mut c) = looper();
    l.command(LoopCommand::Load { slot: 0, audio: vec![0.0; 2 * (BAR + 40)].into(), bars: 1 }, &mut c);
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    run(&mut l, &mut c, 1, |_| 0.0);
    c.events.clear();
    (l, c)
}

/// Lets the loop come round, without playing.
fn pass(l: &mut Looper, c: &mut Collect) -> Vec<f32> {
    let start = l.voice.unwrap().start;
    let rest = BAR - (l.now - start) as usize % BAR;
    run_in(l, c, rest, 64, |_| 0.0);
    run_in(l, c, BAR, 64, |_| 0.0)
}

#[test]
fn a_layer_is_heard_where_it_was_played_and_adds_up_over_the_passes() {
    for offset in [0, 1000, 20_000] {
        let (mut l, mut c) = silent_bar();
        l.set_monitor(false);
        l.set_offset_ms(offset as f32 * 1000.0 / RATE);
        let origin = l.voice.unwrap().start;
        layer(&mut l, &mut c, 0);
        assert!(l.state().snapshot().slot_layers[0] == 0, "published with the next callback");
        // A click on frame 5000 of each of two passes arrives `offset` late.
        let click =
            move |f: u64| if (f - origin) >= offset && (f - origin - offset) % BAR as u64 == 5000 { 0.25 } else { 0.0 };
        run_in(&mut l, &mut c, 2 * BAR - 1, 64, click);
        assert!(l.state().snapshot().layering && l.state().snapshot().undo.is_none());
        layer(&mut l, &mut c, 0);
        run_in(&mut l, &mut c, offset as usize + 100, 64, click);
        assert_eq!(events(&c), [LoopEvent::Layers { slot: 0, layers: 1 }], "offset {offset}");
        let out = pass(&mut l, &mut c);
        for (k, v) in out.iter().enumerate() {
            assert_eq!(*v, if k == 5000 { 0.5 } else { 0.0 }, "offset {offset}, frame {k}");
        }
        assert_eq!(c.freed, 1, "only the buffer of the second tap");
    }
}

/// Plays `level` over the loop for a whole pass.
fn play_over(l: &mut Looper, c: &mut Collect, level: f32) {
    layer(l, c, 0);
    run_in(l, c, BAR, 64, |_| level);
    layer(l, c, 0);
    run_in(l, c, 100, 64, |_| 0.0);
}

#[test]
fn layers_come_off_and_go_back_one_by_one_and_an_export_has_them() {
    let (mut l, mut c) = silent_bar();
    play_over(&mut l, &mut c, 0.5);
    play_over(&mut l, &mut c, 0.25);
    let middle = |l: &mut Looper, c: &mut Collect| pass(l, c)[BAR / 2];
    assert_eq!(middle(&mut l, &mut c), 0.75);
    let undo = LoopCommand::Undo { slot: 0 };
    l.command(undo, &mut c);
    assert_eq!(middle(&mut l, &mut c), 0.5);
    l.command(LoopCommand::Undo { slot: 0 }, &mut c);
    assert_eq!(middle(&mut l, &mut c), 0.0);
    let st = l.state().snapshot();
    assert_eq!((st.undo, st.redo, st.slot_layers[0]), (None, Some(0), 0));
    l.command(LoopCommand::Undo { slot: 0 }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Empty }));
    l.command(LoopCommand::Redo { slot: 0 }, &mut c);
    l.command(LoopCommand::Redo { slot: 0 }, &mut c);
    assert_eq!(middle(&mut l, &mut c), 0.75);
    l.command(LoopCommand::Redo { slot: 0 }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Empty }));

    l.command(LoopCommand::Export { slot: 0, into: buffer() }, &mut c);
    let heard = pass(&mut l, &mut c);
    let (_, audio, frames) = c.exported.take().unwrap();
    assert_eq!(frames as usize, BAR + 40);
    for k in 0..BAR {
        assert_eq!(audio[2 * k], heard[k], "frame {k}");
    }
    assert_eq!(audio[2 * BAR..2 * (BAR + 40)], audio[..2 * 40], "the seam goes on as the loop begins");

    // A new layer takes the place of the one taken off.
    l.command(LoopCommand::Undo { slot: 0 }, &mut c);
    let freed = c.freed;
    play_over(&mut l, &mut c, 0.125);
    assert_eq!((middle(&mut l, &mut c), l.state().snapshot().redo), (0.625, None));
    assert_eq!(c.freed, freed + 2);
}

#[test]
fn a_layer_ends_with_its_loop_and_without_headphones() {
    let ends: [fn(&mut Looper, &mut Collect); 3] = [
        |l, c| l.command(LoopCommand::Stop, c),
        |l, _| l.set_headphones(Some(false)),
        |l, c| {
            l.command(LoopCommand::Load { slot: 1, audio: vec![0.0; 2 * (BAR + 40)].into(), bars: 1 }, c);
            l.command(LoopCommand::Play { slot: 1, switch: Switch::NextBar }, c);
        },
    ];
    for (i, end) in ends.iter().enumerate() {
        let (mut l, mut c) = silent_bar();
        layer(&mut l, &mut c, 0);
        run_in(&mut l, &mut c, 1000, 64, |_| 0.5);
        end(&mut l, &mut c);
        run_in(&mut l, &mut c, BAR + 100, 64, |_| 0.5);
        assert!(!l.state().snapshot().layering, "end {i}");
        assert!(events(&c).contains(&LoopEvent::Layers { slot: 0, layers: 1 }), "end {i}: {:?}", events(&c));
    }
}

/// What was played up to Stop arrives `offset` late: until then the layer needs its loop.
#[test]
fn a_part_is_not_recorded_over_while_its_layer_still_comes_in() {
    let (mut l, mut c) = silent_bar();
    l.set_offset_ms(300.0);
    layer(&mut l, &mut c, 0);
    run_in(&mut l, &mut c, 4000, 64, |_| 0.5);
    l.command(LoopCommand::Stop, &mut c);
    run_in(&mut l, &mut c, 128, 64, |_| 0.5);
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Busy }));
    run_in(&mut l, &mut c, 4000, 64, |_| 0.5);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Layers { slot: 0, layers: 1 }));
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::CountIn { slot: 0 }));
}

#[test]
fn an_export_of_30_minutes_with_all_layers_takes_no_longer_with_large_callbacks() {
    for block in [48, 96, 240, 480, 512, 1024, 4096] {
        let calls = (30 * 60 * 48_000_u64).div_ceil(transfer::export_frames(LAYERS, block));
        let seconds = calls as f32 * block as f32 / 48_000.0;
        assert!(seconds < 60.0, "callbacks of {block} frames: {seconds} s");
    }
}

/// Copying 2 s in a callback of 2 ms made the output run dry on a phone.
#[test]
fn a_capture_is_spread_over_short_callbacks() {
    let (mut l, mut c) = (Looper::new(48_000.0), Collect::default());
    run_in(&mut l, &mut c, 10 * 48_000, 96, |i| (i % 1000) as f32 / 1000.0);
    l.command(LoopCommand::Capture { from: 0, into: vec![0.0; 2 * 9 * 48_000].into() }, &mut c);
    let calls = (9 * 48_000_usize).div_ceil(96 * COPY_SPEED as usize);
    run_in(&mut l, &mut c, (calls - 1) * 96, 96, |_| 0.0);
    assert!(c.captured.is_none(), "not before {calls} callbacks");
    run_in(&mut l, &mut c, 96, 96, |_| 0.0);
    let (from, audio) = c.captured.take().expect("complete");
    assert_eq!(from, 0);
    assert!(audio.chunks(2).enumerate().all(|(i, s)| s[0] == (i % 1000) as f32 / 1000.0));
}

#[test]
fn a_layer_is_refused_where_it_could_not_work() {
    let (mut l, mut c) = silent_bar();
    let refused = |c: &Collect, why| assert_eq!(events(c).last(), Some(&LoopEvent::Refused { slot: Some(0), why }));
    l.command(LoopCommand::Layer { slot: 0, buffer: Box::new([]) }, &mut c);
    refused(&c, Refusal::Slot);
    l.set_headphones(Some(false));
    layer(&mut l, &mut c, 0);
    refused(&c, Refusal::Speaker);
    l.set_headphones(None);
    for _ in 0..LAYERS {
        play_over(&mut l, &mut c, 0.01);
    }
    layer(&mut l, &mut c, 0);
    refused(&c, Refusal::Busy);
    l.command(LoopCommand::Stop, &mut c);
    layer(&mut l, &mut c, 0);
    refused(&c, Refusal::Empty);
}

#[test]
fn layers_go_with_their_part_come_back_with_it_and_are_let_go() {
    let (mut l, mut c) = silent_bar();
    play_over(&mut l, &mut c, 0.5);
    layer(&mut l, &mut c, 0);
    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Busy }));
    layer(&mut l, &mut c, 0);
    run_in(&mut l, &mut c, 100, 64, |_| 0.0);
    l.command(LoopCommand::Delete { slot: 0 }, &mut c);
    run_in(&mut l, &mut c, 1000, 64, |_| 0.0);
    l.command(LoopCommand::Undo { slot: 0 }, &mut c);
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    assert_eq!(pass(&mut l, &mut c)[BAR / 2], 0.5);
    assert_eq!(l.state().snapshot().slot_layers[0], 2);
    let freed = c.freed;
    l.command(LoopCommand::Reset, &mut c);
    assert_eq!(c.freed, freed + 3, "the loop and both layers");
}

#[test]
fn a_part_with_layers_is_not_cut_anew() {
    let (mut l, mut c) = looper();
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    run_in(&mut l, &mut c, 3 * BAR - 1, 64, |_| 0.5);
    l.command(LoopCommand::FinishTake { slot: 0 }, &mut c);
    run_in(&mut l, &mut c, BAR, 64, |_| 0.5);
    let trim = || LoopCommand::TrimRecorded { slot: 0, start: 0, end: 1 };
    layer(&mut l, &mut c, 0);
    layer(&mut l, &mut c, 0);
    run_in(&mut l, &mut c, 100, 64, |_| 0.0);
    l.command(trim(), &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Busy }));
    l.command(LoopCommand::Undo { slot: 0 }, &mut c);
    l.command(trim(), &mut c);
    run_in(&mut l, &mut c, 64, 64, |_| 0.0);
    let st = l.state().snapshot();
    assert_eq!((st.slot_bars[0], st.redo), (1, None), "the layer taken off was for the longer loop");
}

/// The frames at which a click begins in `out`, after at least 1000 frames of silence.
fn clicks(out: &[f32]) -> Vec<usize> {
    let loud = |i: &usize| out[*i] != 0.0 && out[i.saturating_sub(1000)..*i].iter().all(|&v| v == 0.0);
    // The first frame of a click is a sine at 0.
    (0..out.len()).filter(loud).map(|i| i - 1).collect()
}

#[test]
fn the_metronome_clicks_without_a_loop_and_follows_the_tempo() {
    let (mut l, mut c) = looper();
    let beat = BAR / 4;
    l.command(LoopCommand::Metronome(true), &mut c);
    let out = run_in(&mut l, &mut c, BAR + beat / 2, 256, |_| 0.0);
    assert_eq!(clicks(&out), [0, beat, 2 * beat, 3 * beat, BAR]);
    let st = l.state().snapshot();
    assert_eq!((st.running, st.beat, st.beat_phase), (false, 0, 0.5));

    // Half the tempo in the middle of a beat: the other half of it lasts twice as long.
    l.command(LoopCommand::Tempo { bpm: 60.0, beats_per_bar: 4 }, &mut c);
    let out = run_in(&mut l, &mut c, 4 * beat, 256, |_| 0.0);
    assert_eq!(clicks(&out), [beat, 3 * beat]);
    l.command(LoopCommand::Tempo { bpm: 60.0, beats_per_bar: 4 }, &mut c);
    let out = run_in(&mut l, &mut c, 2 * beat, 256, |_| 0.0);
    assert_eq!(clicks(&out), [beat], "the same tempo again changes nothing");

    l.command(LoopCommand::Metronome(false), &mut c);
    assert!(run_in(&mut l, &mut c, BAR, 256, |_| 0.0).iter().all(|&v| v == 0.0));
}

#[test]
fn the_metronome_goes_on_in_time_after_a_loop_stops() {
    let (mut l, mut c) = looper();
    l.command(LoopCommand::Load { slot: 0, audio: vec![0.0; 2 * (BAR + 40)].into(), bars: 1 }, &mut c);
    l.command(LoopCommand::Metronome(true), &mut c);
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    run_in(&mut l, &mut c, BAR + 1000, 256, |_| 0.0);
    l.command(LoopCommand::Stop, &mut c);
    let out = run_in(&mut l, &mut c, BAR, 256, |_| 0.0);
    let beat = BAR / 4;
    assert_eq!(clicks(&out), [beat - 1000, 2 * beat - 1000, 3 * beat - 1000, BAR - 1000]);
}

#[test]
fn over_a_loudspeaker_the_metronome_is_silent_for_a_take_but_keeps_counting() {
    let (mut l, mut c) = looper();
    l.command(LoopCommand::Metronome(true), &mut c);
    for (headphones, heard) in [(Some(true), true), (Some(false), false), (None, false)] {
        l.set_headphones(headphones);
        l.command(LoopCommand::Listening(true), &mut c);
        run_in(&mut l, &mut c, 1000, 256, |_| 0.0);
        let out = run_in(&mut l, &mut c, BAR, 256, |_| 0.0);
        assert_eq!(!clicks(&out).is_empty(), heard, "{headphones:?}");
        l.command(LoopCommand::Listening(false), &mut c);
        let out = run_in(&mut l, &mut c, BAR, 256, |_| 0.0);
        assert_eq!(clicks(&out).len(), 4, "afterwards, {headphones:?}");
        run_in(&mut l, &mut c, BAR - 1000, 256, |_| 0.0);
    }

    // The count-in is heard, the take that follows it is not clicked over.
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    let out = run_in(&mut l, &mut c, 3 * BAR, 256, |_| 0.0);
    let at = clicks(&out);
    assert!(at.len() == 4 && at.iter().all(|&i| i < BAR), "{at:?}");
}

/// At every tempo each click lies within a sample of its beat, a hundred beats on too: no drift.
#[test]
fn the_metronome_keeps_its_speed_for_a_hundred_beats() {
    for bpm in [40.0, 97.0, 120.0, 133.0, 240.0] {
        for block in [96, 441] {
            let (mut l, mut c) = looper();
            l.command(LoopCommand::Tempo { bpm, beats_per_bar: 4 }, &mut c);
            l.command(LoopCommand::Metronome(true), &mut c);
            let beat = 60.0 * RATE as f64 / bpm as f64;
            let out = run_in(&mut l, &mut c, (100.5 * beat) as usize, block, |_| 0.0);
            let at = clicks(&out);
            let off = at.iter().enumerate().map(|(k, &i)| (i as f64 - at[0] as f64 - k as f64 * beat).abs());
            // A bar is a whole number of samples: half a sample at most, on 25 bars.
            let worst = off.fold(0.0, f64::max);
            assert!(at.len() == 101 && worst <= 14.0, "{bpm} BPM, block {block}: {} clicks, {worst} off", at.len());
        }
    }
}

fn retime(l: &Looper, bpm: f32, levels: [Option<f32>; SLOTS]) -> LoopCommand {
    let (state, bar) = (l.state(), BarClock::new(RATE, bpm, 4).samples_per_bar() as usize);
    let bars = state.snapshot().slot_bars;
    LoopCommand::Retime {
        bpm,
        audio: std::array::from_fn(|s| levels[s].map(|v| vec![v; 2 * (bars[s] as usize * bar + 40)].into())),
        revisions: std::array::from_fn(|s| state.slot_revision[s].load(Relaxed)),
    }
}

/// Two silent parts of 2 and 1 bars at 120 BPM.
fn two_parts() -> (Looper, Collect) {
    let (mut l, mut c) = looper();
    l.command(place(0, 2, BAR, 0.0, 120.0, 0, false), &mut c);
    l.command(LoopCommand::Stop, &mut c);
    l.command(LoopCommand::Load { slot: 1, audio: vec![0.0; 2 * (BAR + 40)].into(), bars: 1 }, &mut c);
    run(&mut l, &mut c, BAR, |_| 0.0);
    c.events.clear();
    (l, c)
}

const BOTH: [Option<f32>; SLOTS] = {
    let mut both = [None; SLOTS];
    (both[0], both[1]) = (Some(0.0), Some(0.0));
    both
};

#[test]
fn all_parts_take_another_tempo_and_the_click_and_the_loop_follow() {
    let (mut l, mut c) = two_parts();
    let freed = c.freed;
    let cmd = retime(&l, 150.0, BOTH);
    l.command(cmd, &mut c);
    assert_eq!(events(&c), [LoopEvent::Retimed { bpm: 150.0 }]);
    assert_eq!(c.freed, freed + 2, "the old loops go back");
    run(&mut l, &mut c, 1, |_| 0.0);
    let st = l.state().snapshot();
    assert_eq!((st.bpm, st.click_bpm, st.slot_bars[0], st.slot_bars[1]), (150.0, 150.0, 2, 1));

    l.command(LoopCommand::Metronome(true), &mut c);
    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    let beat = BAR / 5; // 0.4 s of a bar of 2 s
    let out = run_in(&mut l, &mut c, 16 * beat + 100, 256, |_| 0.0);
    assert_eq!(clicks(&out), (0..=16).map(|k| k * beat).collect::<Vec<_>>());
}

#[test]
fn another_tempo_is_refused_whole_while_a_part_plays_or_when_one_changed() {
    let (mut l, mut c) = two_parts();
    let busy = LoopEvent::Refused { slot: None, why: Refusal::Busy };
    let stale = retime(&l, 150.0, BOTH);
    l.command(LoopCommand::Load { slot: 1, audio: vec![0.0; 2 * (BAR + 40)].into(), bars: 1 }, &mut c);
    let freed = c.freed;
    l.command(stale, &mut c);
    assert_eq!((events(&c).last(), c.freed), (Some(&busy), freed + 2), "a part was replaced meanwhile");

    let one_missing = std::array::from_fn(|s| BOTH[s].filter(|_| s == 0));
    let cmd = retime(&l, 150.0, one_missing);
    l.command(cmd, &mut c);
    assert_eq!(events(&c).last(), Some(&busy), "a part would be left behind");

    l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
    run(&mut l, &mut c, 10, |_| 0.0);
    let cmd = retime(&l, 150.0, BOTH);
    l.command(cmd, &mut c);
    assert_eq!(events(&c).last(), Some(&busy), "a part plays");
    assert_eq!(l.state().snapshot().bpm, 120.0);
}

/// The microphone's delay: the quiet last bar is only known once the shorter loop already plays.
#[test]
fn a_part_that_waits_for_the_loop_end_comes_at_the_end_of_the_shortened_loop() {
    let (mut l, mut c) = looper();
    l.set_offset_ms(100.0);
    l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
    let playing = |f: u64| if f < (2 * BAR) as u64 { 0.5 } else { 0.0 };
    run_in(&mut l, &mut c, 3 * BAR - 100, 64, playing);
    l.command(LoopCommand::FinishTake { slot: 0 }, &mut c);
    run_in(&mut l, &mut c, 164, 64, playing);
    l.command(LoopCommand::Load { slot: 1, audio: vec![0.1; 2 * (BAR + 40)].into(), bars: 1 }, &mut c);
    assert_eq!(l.slots[0].len, 2 * BAR as u64, "not known yet");
    l.command(LoopCommand::Play { slot: 1, switch: Switch::LoopEnd }, &mut c);
    run_in(&mut l, &mut c, 2_000, 64, playing);
    let start = l.voice.unwrap().start;
    assert_eq!(l.slots[0].len, BAR as u64);
    run_in(&mut l, &mut c, BAR + BAR / 2, 64, playing);
    let voice = l.voice.unwrap();
    assert_eq!((voice.slot, voice.start), (1, start + BAR as u64));
}

#[test]
fn a_new_ring_waits_while_the_app_listens() {
    let (mut l, mut c) = looper();
    let old = l.ring_frames();
    l.command(LoopCommand::Listening(true), &mut c);
    l.command(LoopCommand::Ring { buffer: ring_buffer(RATE, 60.0) }, &mut c);
    run(&mut l, &mut c, 10, ramp);
    assert_eq!(l.ring_frames(), old, "what was played is still wanted");
    l.command(LoopCommand::Listening(false), &mut c);
    run(&mut l, &mut c, 1, ramp);
    assert_ne!(l.ring_frames(), old);
}

#[test]
fn a_new_tempo_right_on_a_beat_does_not_swallow_its_click() {
    let (mut l, mut c) = looper();
    let beat = BAR / 4;
    l.command(LoopCommand::Metronome(true), &mut c);
    run_in(&mut l, &mut c, BAR + beat, 100, |_| 0.0);
    l.command(LoopCommand::Tempo { bpm: 60.0, beats_per_bar: 4 }, &mut c);
    let out = run_in(&mut l, &mut c, 4 * beat + 100, 100, |_| 0.0);
    // `clicks` wants silence before a click, so the first one is looked at by itself.
    assert!(out[..100].iter().any(|&v| v != 0.0), "the beat it changed on");
    assert_eq!(clicks(&out[1000..]), [2 * beat - 1000, 4 * beat - 1000]);
}

/// Stopped over a delayed microphone, the layer still gets what was played until then.
#[test]
fn another_tempo_is_refused_while_the_last_of_a_layer_arrives() {
    let (mut l, mut c) = silent_bar();
    l.set_offset_ms(100.0);
    layer(&mut l, &mut c, 0);
    run_in(&mut l, &mut c, BAR / 2, 64, |_| 0.1);
    l.command(LoopCommand::Stop, &mut c);
    run_in(&mut l, &mut c, 400, 64, |_| 0.1);
    assert!(l.layering.is_some() && l.fading.is_none(), "only the layer is still under way");
    let parts = std::array::from_fn(|s| BOTH[s].filter(|_| s == 0));
    let cmd = retime(&l, 150.0, parts);
    l.command(cmd, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: None, why: Refusal::Busy }));
    run_in(&mut l, &mut c, 2_000, 64, |_| 0.0);
    let cmd = retime(&l, 150.0, parts);
    l.command(cmd, &mut c);
    assert_eq!(events(&c).last(), Some(&LoopEvent::Retimed { bpm: 150.0 }));
}
