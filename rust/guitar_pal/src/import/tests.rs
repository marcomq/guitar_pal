use std::fs;
use std::path::PathBuf;

use super::*;
use crate::song;

const RATE: u32 = 48_000;

fn part(name: &str, start_s: f64, end_s: f64, bars: u32) -> Part {
    Part { name: name.into(), group: 0, start_s, end_s, bars }
}

/// At 120 BPM in 4/4, two seconds a bar, one section after the other from 0.5 s.
fn sheet(sections: &[(&str, u32)]) -> Sheet {
    let mut at = 0.5;
    let parts = sections.iter().map(|&(name, bars)| {
        let from = at;
        at += 2.0 * bars as f64;
        part(name, from, at, bars)
    });
    Sheet { bpm: 120.0, beats_per_bar: 4, sections: parts.collect() }
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guitar_pal_import_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn every_different_part_gets_one_slot() {
    let song = sheet(&[("Intro", 4), ("Verse", 8), ("Chorus", 8), ("Verse", 16), ("Chorus", 8), ("Chorus", 8)]);
    let plan = song.plan().unwrap();
    assert_eq!(plan.slots, [0, 1, 2]);
    assert_eq!(plan.song, [(0, 1), (1, 1), (2, 1), (1, 2), (2, 2)]);
    let shorter = sheet(&[("Verse", 8), ("Verse", 4)]).plan().unwrap();
    assert_eq!((shorter.slots, shorter.song), (vec![0, 1], vec![(0, 1), (1, 1)]));
}

#[test]
fn says_why_a_song_can_not_become_parts() {
    let problem = |s: &Sheet| s.parts_problem().unwrap_or_default();
    let names: Vec<String> = (0..9).map(|i| format!("P{i}")).collect();
    let many: Vec<(&str, u32)> = names.iter().map(|n| (n.as_str(), 4)).collect();
    assert!(problem(&sheet(&many)).contains("9 different parts"));
    let long: Vec<(&str, u32)> = (0..70).map(|i| (["Verse", "Chorus"][i % 2], 4)).collect();
    assert!(problem(&sheet(&long)).contains("70 sections"));
    assert_eq!(problem(&sheet(&[("Verse", 100)])), "", "a part may be long");
    assert!(problem(&sheet(&[("Song", 0)])).contains("No bars"));
    let mut uneven = sheet(&[("Verse", 8), ("Chorus", 8)]);
    uneven.sections[1].end_s += 1.0;
    assert_eq!(problem(&uneven), "", "players drift");
    uneven.sections[1].end_s += 1.0;
    assert!(problem(&uneven).contains("Chorus"));
}

#[test]
fn a_song_of_too_many_parts_has_its_single_ones_joined() {
    let mut song = sheet(&[
        ("Intro", 4),
        ("Verse", 8),
        ("Chorus", 8),
        ("Bridge", 8),
        ("Bridge 2", 4),
        ("Bridge 3", 4),
        ("Verse", 8),
        ("Bridge 4", 8),
        ("Chorus", 8),
        ("Bridge 5", 24),
        ("Outro", 4),
    ]);
    let end = song.sections[10].end_s;
    assert!(song.plan().is_err());
    song.join_until_it_fits();
    let shown: Vec<_> = song.sections.iter().map(|s| (s.name.as_str(), s.bars)).collect();
    assert_eq!(shown[3..6], [("Bridge", 8), ("Bridge 2", 8), ("Verse", 8)]);
    assert_eq!((shown.len(), song.plan().unwrap().slots.len()), (10, 8));
    assert_eq!(song.sections[9].end_s, end);
}

#[test]
fn a_part_of_a_numbered_name_gets_the_next_number() {
    let names = parts::slot_names(["Bridge", "Bridge 2", "Bridge 2", "7"].into_iter());
    assert_eq!(names[..4], ["Bridge", "Bridge 2", "Bridge 3", "7"]);
}

#[test]
fn parts_are_cut_to_their_bars_and_named_apart() {
    let mut sheet = sheet(&[("Verse", 2), ("Bridge", 1), ("Verse", 1)]);
    // Played one percent slower than the song's tempo.
    sheet.sections[0].end_s += 0.04;
    let audio = (0..10 * RATE as usize).flat_map(|i| [(i / 100) as i16; 2]).collect();
    let import = Import { sheet, rate: RATE, audio };
    let dir = folder("parts");
    assert_eq!(import.write_parts(&dir, "Mine").unwrap(), [(0, 1), (1, 1), (2, 1)]);
    assert!(import.write_parts(&dir, "Mine").is_err(), "never over another song");
    let song = song::read(&dir.join("Mine")).unwrap();
    assert_eq!(song.names[..3], ["Verse", "Bridge", "Verse 2"]);
    assert_eq!(song.loops.iter().map(|l| l.bars).collect::<Vec<_>>(), [2, 1, 1]);
    let (_, verse) = song::read_wav(&dir.join("Mine").join(&song.loops[0].file)).unwrap();
    assert_eq!(verse.len() / 2, 4 * RATE as usize + 240);
    let at = |s: f32| verse[2 * (s * RATE as f32) as usize] * 32_768.0;
    // From 0.5 s of the song to 4.54 s: 240 to 2179 hundreds of frames.
    assert!((at(0.0) - 240.0).abs() <= 1.0 && (at(4.0) - 2179.2).abs() <= 1.0, "{} {}", at(0.0), at(4.0));
    let short = Import { audio: import.audio[..2 * RATE as usize].into(), ..import };
    assert!(short.write_parts(&dir, "Short").unwrap_err().to_string().contains("after the song"));
    fs::remove_dir_all(&dir).unwrap();
}

/// The one loop of `import` as it was written: the song, and the loop's frames without the seam.
fn whole(import: &Import, name: &str) -> (song::Song, Vec<[f32; 2]>) {
    let dir = folder(name);
    assert_eq!(import.write_whole(&dir, "Mine").unwrap(), [(0, 1)]);
    assert!(import.write_whole(&dir, "Mine").is_err(), "never over another song");
    let song = song::read(&dir.join("Mine")).unwrap();
    let (_, audio) = song::read_wav(&dir.join("Mine").join(&song.loops[0].file)).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!((song.loops.len(), song.names[0].as_str()), (1, WHOLE));
    let mut frames = audio.as_chunks::<2>().0.to_vec();
    frames.truncate(frames.len() - 240);
    (song, frames)
}

/// Sound from `from` to `to`, silence around it; every frame differs from the next.
fn sounding(from: f64, to: f64, seconds: f64) -> Arc<[i16]> {
    let at = |s: f64| (s * RATE as f64) as usize;
    let sample = |i: usize| if (at(from)..at(to)).contains(&i) { 1000 + (i % 20_000) as i16 } else { 0 };
    (0..at(seconds)).flat_map(|i| [sample(i), -sample(i)]).collect()
}

#[test]
fn a_whole_song_is_one_loop_with_nothing_cut_off() {
    // 40 bars, 80 s, are more than a part can be recorded; half a second before them and one after them sound too.
    let sheet = sheet(&[("Verse", 16), ("Chorus", 24)]);
    let import = Import { sheet, rate: RATE, audio: sounding(0.1, 81.5, 83.0) };
    let (song, frames) = whole(&import, "whole");
    assert!((song.bpm - 120.0).abs() < 0.001, "{}", song.bpm);
    // The bars of the song, and one filled up at either end.
    assert_eq!((song.loops[0].bars, frames.len()), (42, 84 * RATE as usize));
    // The first bar line of the song, at 0.5 s, is the second one of the loop.
    let shift = 3 * RATE as usize / 2;
    let same = import.audio.as_chunks::<2>().0.iter().enumerate().take(frames.len() - shift);
    assert!(same.into_iter().all(|(i, s)| frames[i + shift] == s.map(|x| x as f32 / 32_768.0)));
    assert!(frames[..shift].iter().all(|f| *f == [0.0; 2]));
}

#[test]
fn a_song_that_starts_and_ends_on_its_bar_lines_gets_no_empty_bar() {
    let sheet = sheet(&[("Verse", 8)]);
    // The beat was found a little late, and the last sound rings a little over.
    let import = Import { sheet, rate: RATE, audio: sounding(0.46, 16.52, 18.0) };
    let (song, frames) = whole(&import, "tight");
    assert_eq!((song.loops[0].bars, frames.len()), (8, 16 * RATE as usize));
    assert!(frames[0][0] > 0.03, "it starts with the first sound: {}", frames[0][0]);
}

#[test]
fn a_song_without_a_beat_is_one_loop_too() {
    let dir = folder("no_beat");
    let original = dir.join("My Tune.WAV");
    let tone = |i: usize| 0.5 * (i as f32 * 0.05).sin();
    let stereo: Vec<f32> = (0..5 * 44_100).flat_map(|i| [tone(i), -tone(i)]).collect();
    song::write_wav(&original, 44_100, &stereo).unwrap();
    let import = Import::open(&original, RATE, 4).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    let seconds = import.seconds();
    assert!((seconds - 5.0).abs() < 0.001, "{seconds} s");
    assert_eq!(import.sheet.bpm, 0.0);
    assert_eq!(import.sheet.sections, [part(WHOLE, 0.0, seconds, 0)]);
    assert_eq!(import.track().sections[..], [Span { start: 0, end: import.audio.len() / 2, bars: 0 }]);
    let (song, frames) = whole(&import, "no_beat_loop");
    assert_eq!(song.loops[0].bars, 3);
    assert!((song.bpm - 144.0).abs() < 0.1, "{}", song.bpm);
    assert!((frames.len() as f64 / RATE as f64 - 5.0).abs() < 0.001);
}

/// `tone.mp3`: two seconds at 44.1 kHz, 440 Hz left and 880 Hz right.
#[test]
fn an_mp3_is_decoded_in_stereo_at_the_rate_of_the_audio() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tone.mp3");
    let stereo = song_parts::decode(&path, RATE).unwrap();
    let seconds = stereo.len() as f64 / 2.0 / RATE as f64;
    assert!((1.99..2.12).contains(&seconds), "{seconds} s");
    for (channel, freq) in [(0, 440.0), (1, 880.0)] {
        let one: Vec<f32> = stereo[RATE as usize..3 * RATE as usize].iter().skip(channel).step_by(2).copied().collect();
        let ups = one.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32;
        assert!((ups - freq).abs() <= 1.0, "channel {channel}: {ups} Hz");
    }
}

#[test]
fn a_large_cover_picture_does_not_hide_the_mp3() {
    let tone = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tone.mp3")).unwrap();
    // An ID3v2.3 tag of 2 MiB: its size in four times 7 bits, then padding.
    let mut file = b"ID3\x03\x00\x00\x01\x00\x00\x00".to_vec();
    file.resize(10 + (1 << 21), 0);
    file.extend(tone);
    let dir = folder("cover");
    let path = dir.join("covered.mp3");
    fs::write(&path, file).unwrap();
    assert!(song_parts::decode(&path, RATE).unwrap().len() > 3 * RATE as usize);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_wav_too_long_is_refused_by_its_header() {
    let dir = folder("long");
    let path = dir.join("hour.wav");
    song::write_wav(&path, 100, &vec![0.0; 2 * 100 * 60 * 13]).unwrap();
    let error = Import::open(&path, RATE, 4).err().unwrap().to_string();
    assert!(error.contains("longer than 12 minutes"), "{error}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn other_files_are_refused() {
    let dir = folder("other");
    let path = dir.join("notes.mp3");
    for content in ["", "abc", &"this is no song at all. ".repeat(500)] {
        fs::write(&path, content).unwrap();
        assert!(Import::open(&path, RATE, 4).is_err(), "{:?}", &content[..content.len().min(9)]);
    }
    assert!(Import::open(&dir.join("missing.mp3"), RATE, 4).is_err());
    fs::remove_dir_all(&dir).unwrap();
}
