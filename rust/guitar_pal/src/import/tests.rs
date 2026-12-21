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
    Sheet { bpm: 120.0, beats_per_bar: 4, sections: parts.collect(), file: "song.wav".into() }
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
    let long: Vec<(&str, u32)> = (0..18).map(|i| (["Verse", "Chorus"][i % 2], 4)).collect();
    assert!(problem(&sheet(&long)).contains("18 sections"));
    assert!(problem(&sheet(&[("Verse", 33)])).contains("Verse is too long"));
    assert!(problem(&sheet(&[("Song", 0)])).contains("No bars"));
    // 29 bars at 116 BPM are exactly 60 s, and these were played a little faster.
    let mut close = sheet(&[("Verse", 29)]);
    (close.bpm, close.sections[0].end_s) = (115.5, 60.3);
    assert!(problem(&close).contains("too long"), "{}", problem(&close));
    let mut uneven = sheet(&[("Verse", 8), ("Chorus", 8)]);
    uneven.sections[1].end_s += 1.0;
    assert!(problem(&uneven).contains("Chorus"));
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

#[test]
fn a_song_is_kept_whole_and_opened_again() {
    let dir = folder("keep");
    let original = dir.join("My Tune.WAV");
    let tone = |i: usize| 0.5 * (i as f32 * 0.05).sin();
    let stereo: Vec<f32> = (0..44_100).flat_map(|i| [tone(i), -tone(i)]).collect();
    song::write_wav(&original, 44_100, &stereo).unwrap();
    let mut import = Import::open(&original, RATE, 4).unwrap();
    let seconds = import.seconds();
    assert!((seconds - 1.0).abs() < 0.001, "{seconds} s");
    assert_eq!(import.sheet.bpm, 0.0);
    assert_eq!(import.sheet.sections, [part(WHOLE, 0.0, seconds, 0)]);
    import.sheet.sections[0].name = "Riff".into();
    let imports = dir.join("imports");
    import.keep(&original, &imports, "My Tune").unwrap();
    assert_eq!(list(&imports), ["My Tune"]);
    let again = Import::reopen(&imports, "My Tune", RATE).unwrap();
    assert_eq!(again.sheet, import.sheet);
    assert_eq!(again.audio, import.audio);
    // Saved over itself, and with a sheet that leads out of its folder.
    let at = imports.join("My Tune");
    again.keep(&at.join("song.wav"), &imports, "My Tune").unwrap();
    let sheet = fs::read_to_string(at.join(FILE)).unwrap();
    fs::write(at.join(FILE), sheet.replace("song.wav", "../../song.wav")).unwrap();
    let again = Import::reopen(&imports, "My Tune", RATE).unwrap();
    assert_eq!((again.sheet.file.as_str(), &again.audio), ("song.wav", &import.audio));
    let track = again.track();
    assert_eq!(track.sections[..], [Span { start: 0, end: import.audio.len() / 2, bars: 0 }]);
    fs::remove_dir_all(&dir).unwrap();
}

/// `tone.mp3`: two seconds at 44.1 kHz, 440 Hz left and 880 Hz right.
#[test]
fn an_mp3_is_decoded_in_stereo_at_the_rate_of_the_audio() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tone.mp3");
    let stereo = decode::decode(&path, RATE).unwrap();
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
    assert!(decode::decode(&path, RATE).unwrap().len() > 3 * RATE as usize);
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
