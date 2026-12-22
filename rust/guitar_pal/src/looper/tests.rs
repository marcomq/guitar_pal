use std::sync::atomic::Ordering;

use super::*;

#[test]
fn names_are_found_by_case_synonym_and_new_name() {
    let mut s = Slots::default();
    assert_eq!(s.find(" chorus "), Some(2));
    assert_eq!(s.find("Strophe"), Some(1));
    assert_eq!(s.find("REFRAIN"), Some(2));
    assert_eq!(s.find("nope"), None);
    assert!(s.rename(1, "Verse 2"));
    assert_eq!(s.find("verse 2"), Some(1));
    assert_eq!(s.find("strophe"), None);
    assert!(!s.rename(0, "chorus"));
    assert!(!s.rename(0, "  "));
    assert!(!s.rename(SLOTS, "x"));
}

#[test]
fn select_records_an_empty_slot_and_ends_its_take() {
    let (mut desk, mut audio, _) = Desk::new();
    assert!(desk.act(LoopAction::Select, Some("verse")).is_err());
    let state = Arc::new(LoopState::default());
    desk.attach(8_000.0, state.clone());
    assert!(desk.act(LoopAction::Play, None).is_err());
    desk.act(LoopAction::Select, Some("Strophe")).unwrap();
    assert!(matches!(audio.next_command(), Some((LoopCommand::Record { slot: 1, buffer }, 0)) if !buffer.is_empty()));
    state.recording.store(1, Ordering::Relaxed);
    desk.act(LoopAction::Select, Some("verse")).unwrap();
    assert!(matches!(audio.next_command(), Some((LoopCommand::Record { slot: 1, buffer }, 0)) if buffer.is_empty()));
    state.recording.store(-1, Ordering::Relaxed);
    state.slot_bars[1].store(4, Ordering::Relaxed);
    desk.set_switch_at_loop_end(true);
    desk.act(LoopAction::Select, Some("verse")).unwrap();
    assert!(matches!(audio.next_command(), Some((LoopCommand::Play { slot: 1, switch: Switch::LoopEnd }, 0))));
    state.slot_bars[3].store(2, Ordering::Relaxed);
    desk.act(LoopAction::Play, None).unwrap();
    assert!(matches!(audio.next_command(), Some((LoopCommand::Play { slot: 1, .. }, 0))));

    state.recording.store(2, Ordering::Relaxed);
    desk.act_late(LoopAction::Select, Some("verse"), 500).unwrap();
    assert!(matches!(audio.next_command(), Some((LoopCommand::Record { slot: 2, buffer }, 4000)) if buffer.is_empty()));
    assert!(matches!(audio.next_command(), Some((LoopCommand::Play { slot: 1, .. }, 4000))));
}

#[test]
fn new_parts_are_named_in_turn_and_a_taken_name_gets_a_number() {
    let (mut desk, mut audio, _) = Desk::new();
    let mut bars = [0; SLOTS];
    for (slot, want) in [(0, "Verse"), (1, "Chorus"), (2, "Bridge"), (3, "Solo"), (4, "Verse 2")] {
        assert_eq!(desk.name_new_part(slot, &bars), want);
        bars[slot] = 4;
    }
    let names = desk.slots().names().clone();
    assert_eq!(names[..5], ["Verse", "Chorus", "Bridge", "Solo", "Verse 2"].map(String::from));
    assert!(names.iter().enumerate().all(|(i, n)| !names[..i].contains(n)), "{names:?}");
    assert_eq!(desk.name_part(3, "Intro", &bars).unwrap(), "Intro");
    assert_eq!(desk.name_part(4, "Chorus", &bars).unwrap(), "Chorus 2");
    assert_eq!(desk.name_part(1, "chorus", &bars).unwrap(), "chorus");
    assert_eq!(desk.name_part(2, "Ä", &bars).unwrap(), "Ä");
    assert_eq!(desk.name_part(0, "ä", &bars).unwrap(), "ä 2");
    assert_eq!(desk.slots().find("Ä"), Some(2));

    desk.song(&[(3, 1), (0, 2), (1, 1)], true).unwrap();
    assert!(matches!(audio.next_command(), Some((LoopCommand::Song { len: 3, again: 1, .. }, 0))));
    desk.song(&[(3, 1), (0, 2)], false).unwrap();
    assert!(matches!(audio.next_command(), Some((LoopCommand::Song { len: 2, again: 0, .. }, 0))));
}

#[test]
fn undo_gives_a_deleted_part_its_name_back() {
    let (mut desk, _audio, _) = Desk::new();
    let state = Arc::new(LoopState::default());
    desk.attach(8_000.0, state.clone());
    assert!(desk.undo().is_err());
    state.slot_bars[1].store(4, Ordering::Relaxed);
    for (taken, want) in [(false, "Verse"), (true, "Verse 2")] {
        desk.act(LoopAction::Clear, Some("Verse")).unwrap();
        state.slot_bars[1].store(0, Ordering::Relaxed);
        state.undo.store(1, Ordering::Relaxed);
        if taken {
            let bars = state.snapshot().slot_bars;
            assert_eq!(desk.name_new_part(2, &bars), "Verse");
            state.slot_bars[2].store(4, Ordering::Relaxed);
        }
        desk.undo().unwrap();
        state.slot_bars[1].store(4, Ordering::Relaxed);
        assert_eq!(desk.slots().names()[1], want);
    }
}

#[test]
fn undo_does_not_give_a_new_part_the_name_of_one_deleted_before() {
    let (mut desk, _audio, _) = Desk::new();
    let state = Arc::new(LoopState::default());
    desk.attach(8_000.0, state.clone());
    state.slot_bars[1].store(4, Ordering::Relaxed);
    desk.act(LoopAction::Clear, Some("Verse")).unwrap();
    state.slot_bars[1].store(0, Ordering::Relaxed);
    desk.act(LoopAction::Record, Some("Verse")).unwrap();
    desk.rename("Verse", "Riff").unwrap();
    // Riff is recorded again and stopped while counting in: the slot is empty, and undo has the first Riff.
    state.slot_bars[1].store(4, Ordering::Relaxed);
    desk.act(LoopAction::Record, Some("Riff")).unwrap();
    state.slot_bars[1].store(0, Ordering::Relaxed);
    state.undo.store(1, Ordering::Relaxed);
    desk.undo().unwrap();
    assert_eq!(desk.slots().names()[1], "Riff");
}

#[test]
fn a_delete_that_is_refused_does_not_cost_the_deleted_part_its_name() {
    let (mut desk, _audio, _) = Desk::new();
    let state = Arc::new(LoopState::default());
    desk.attach(8_000.0, state.clone());
    for slot in [1, 2] {
        state.slot_bars[slot].store(4, Ordering::Relaxed);
    }
    desk.act(LoopAction::Clear, Some("Verse")).unwrap();
    state.slot_bars[1].store(0, Ordering::Relaxed);
    state.undo.store(1, Ordering::Relaxed);
    desk.rename("Verse", "Free").unwrap();
    desk.act(LoopAction::Clear, Some("Chorus")).unwrap();
    desk.undo().unwrap();
    assert_eq!(desk.slots().names()[1], "Verse");
}

#[test]
fn a_song_of_too_many_parts_is_refused_whole() {
    let (mut desk, mut audio, _) = Desk::new();
    assert!(desk.song(&[(0, 1); SONG_PARTS + 1], false).is_err());
    assert!(audio.next_command().is_none());
    desk.song(&[(0, 1); SONG_PARTS], false).unwrap();
    assert!(matches!(audio.next_command(), Some((LoopCommand::Song { len: SONG_PARTS, .. }, 0))));
}

#[test]
fn a_loaded_loop_comes_back_as_an_export() {
    let (mut desk, mut audio, _reports) = Desk::new();
    let mut looper = fx::looper::Looper::new(8_000.0);
    desk.attach(8_000.0, looper.state());
    // 120 BPM in 4/4 at 8 kHz: 16 000 frames a bar, and 40 of seam.
    let frames = 2 * 16_000 + 40;
    desk.load(2, vec![0.25; 2 * frames].into(), 2).unwrap();
    desk.export(2).unwrap();
    let (mut left, mut right) = (vec![0.0; 256], vec![0.0; 256]);
    for _ in 0..10 {
        while let Some((cmd, late)) = audio.next_command() {
            looper.command_late(cmd, late, &mut audio);
        }
        looper.process(&mut left, &mut right, &mut audio);
    }
    let (slot, pcm, got, _) = desk.take_export().expect("the export");
    assert_eq!((slot, got), (2, frames as u64));
    assert!(pcm[..2 * frames].iter().all(|&v| v == 0.25));
}
