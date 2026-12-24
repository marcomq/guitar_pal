use std::f32::consts::TAU;

use super::*;

const RATE: f32 = 48_000.0;
const G: &[f32] = &[98.0, 123.5, 146.8, 196.0, 246.9];
const D: &[f32] = &[146.8, 220.0, 293.7, 370.0];
const EM: &[f32] = &[82.4, 123.5, 164.8, 196.0, 246.9];
const C: &[f32] = &[130.8, 164.8, 196.0, 261.6];
const AM: &[f32] = &[110.0, 164.8, 220.0, 261.6];
const F: &[f32] = &[87.3, 130.8, 174.6, 220.0, 261.6];
const DM: &[f32] = &[146.8, 220.0, 293.7, 349.2];

/// A section as it is played: its chords (one a bar, over and over), how loud, and whether drums play along.
#[derive(Clone, Copy)]
struct Part {
    name: &'static str,
    chords: &'static [&'static [f32]],
    bars: usize,
    level: f32,
    drums: bool,
}

const INTRO: Part = Part { name: "Intro", chords: &[EM, C], bars: 4, level: 0.4, drums: false };
const VERSE: Part = Part { name: "Verse", chords: &[AM, F, C, G], bars: 8, level: 0.6, drums: true };
const CHORUS: Part = Part { name: "Chorus", chords: &[C, G, AM, F], bars: 8, level: 1.0, drums: true };
const BRIDGE: Part = Part { name: "Bridge", chords: &[DM, EM, DM, G], bars: 8, level: 0.6, drums: false };
const OUTRO: Part = Part { name: "Outro", chords: &[D, D], bars: 4, level: 0.35, drums: false };

struct Song {
    audio: Vec<f32>,
    /// The first sample of each part.
    starts: Vec<usize>,
}

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// Plays `parts` with `lead_s` of silence before, the tempo rising by `drift` until the end.
fn play(parts: &[Part], bpm: f32, meter: usize, lead_s: f32, drift: f32, seed: u32) -> Song {
    let mut noise = Noise(seed * 7919 + 1);
    let bars: usize = parts.iter().map(|p| p.bars).sum();
    let mut audio = vec![0.0; ((lead_s + (bars * meter) as f32 * 60.0 / bpm + 3.0) * RATE) as usize];
    let (mut t, mut done, mut starts) = (lead_s, 0, Vec::new());
    for p in parts {
        starts.push((t * RATE) as usize);
        for beat in 0..p.bars * meter {
            let step = 60.0 / (bpm * (1.0 + drift * done as f32 / (bars * meter) as f32));
            let on_one = beat % meter == 0;
            let level = 0.12 * p.level * if on_one { 1.0 } else { 0.75 } * (1.0 + 0.1 * noise.next());
            let at = ((t + 0.012 * noise.next().abs()) * RATE) as usize;
            for (half, soft) in [(0.0, 1.0), (0.5, 0.55)] {
                let from = at + (half * step * RATE) as usize;
                strum(&mut audio[from..], p.chords[beat / meter % p.chords.len()], soft * level, step, &mut noise);
            }
            if p.drums {
                let freq = if on_one { 60.0 } else { 0.0 };
                drum(&mut audio[at..], freq, 0.15 * p.level, &mut noise);
            }
            t += step;
            done += 1;
        }
    }
    Song { audio, starts }
}

fn strum(out: &mut [f32], chord: &[f32], level: f32, step: f32, noise: &mut Noise) {
    let ring = (step * RATE * 0.9) as usize;
    let phase: Vec<f32> = chord.iter().map(|_| noise.next()).collect();
    for (i, s) in out.iter_mut().take(ring).enumerate() {
        let t = i as f32 / RATE;
        let fade = (-3.0 * t / step).exp() * (t / 0.003).min(1.0) * ((ring - i) as f32 / 480.0).min(1.0);
        for (f, p) in chord.iter().zip(&phase) {
            let tone = |k: f32| (TAU * (f * k * t + p)).sin() / k;
            *s += level * fade * (tone(1.0) + tone(2.0) + tone(3.0));
        }
    }
}

/// A bass drum at `freq`, or a snare for 0.
fn drum(out: &mut [f32], freq: f32, level: f32, noise: &mut Noise) {
    for (i, s) in out.iter_mut().take((0.12 * RATE) as usize).enumerate() {
        let t = i as f32 / RATE;
        let x = if freq > 0.0 { (TAU * freq * t).sin() } else { noise.next() };
        *s += level * x * (-30.0 * t).exp();
    }
}

/// Sings a random note of C major on most beats, never the same twice.
fn sing(song: &mut Song, bpm: f32, level: f32, seed: u32) {
    let mut noise = Noise(seed * 104_729 + 1);
    let beat = (60.0 / bpm * RATE) as usize;
    let first = song.starts[0];
    let last = song.audio.len() - 3 * RATE as usize;
    for note in song.audio[first..last].chunks_mut(beat) {
        let pick = ((noise.next() + 1.0) * 5.0) as usize;
        let Some(freq) = [261.6, 293.7, 329.6, 349.2, 392.0, 440.0, 493.9, 523.3].get(pick) else { continue };
        for (i, s) in note.iter_mut().enumerate() {
            let t = i as f32 / RATE;
            let fade = (t / 0.04).min((beat - i) as f32 / RATE / 0.05).min(1.0);
            *s += level * fade * (1..6).map(|k| (TAU * freq * k as f32 * t).sin() / k as f32).sum::<f32>();
        }
    }
}

/// "Intro 4 | Verse 8 | ..."
fn shown(s: &Structure) -> String {
    s.sections.iter().map(|s| format!("{} {}", s.name, s.bars)).collect::<Vec<_>>().join(" | ")
}

fn expected(parts: &[Part]) -> String {
    parts.iter().map(|p| format!("{} {}", p.name, p.bars)).collect::<Vec<_>>().join(" | ")
}

const POP: [Part; 8] = [INTRO, VERSE, CHORUS, VERSE, CHORUS, BRIDGE, CHORUS, OUTRO];

#[test]
fn a_pop_song_is_found_at_any_tempo() {
    for (bpm, seed) in [(76.0, 1), (92.0, 2), (92.0, 11), (120.0, 3), (138.0, 4), (138.0, 12)] {
        let song = play(&POP, bpm, 4, 0.7, 0.0, seed);
        let s = structure(&song.audio, RATE, 4).expect("a structure");
        println!("{bpm}: {:.2} BPM  {}", s.bpm, shown(&s));
        assert!((s.bpm - bpm).abs() < 0.5, "{} instead of {bpm}", s.bpm);
        assert_eq!(shown(&s), expected(&POP), "at {bpm}");
        for (section, &start) in s.sections.iter().zip(&song.starts) {
            let off = (section.start as f32 - start as f32) / RATE;
            assert!(off.abs() < 0.03, "{} begins {off} s off", section.name);
        }
    }
}

#[test]
fn verse_and_chorus_of_one_loudness_and_odd_lengths_are_told_apart() {
    let even = |p: Part, bars: usize| Part { level: 0.8, drums: true, bars, ..p };
    let parts = [even(VERSE, 16), even(CHORUS, 8), even(BRIDGE, 4), even(VERSE, 12), even(CHORUS, 16)];
    let song = play(&parts, 104.0, 4, 1.1, 0.0, 9);
    let s = structure(&song.audio, RATE, 4).unwrap();
    println!("{:.1} BPM {}", s.bpm, shown(&s));
    assert_eq!(shown(&s), "Verse 16 | Chorus 8 | Bridge 4 | Verse 12 | Chorus 16");
}

/// As in "Pink Lady": a chorus with a quiet bar at its end shifts the second verse off the grid of 4 bars.
#[test]
fn a_verse_that_comes_back_off_the_grid_keeps_its_length() {
    let verse = Part { chords: &[AM, F, C, G, AM, EM, DM, G], bars: 16, ..VERSE };
    let rest = Part { chords: &[F], bars: 1, level: 0.3, drums: false, ..CHORUS };
    let song = play(&[verse, CHORUS, rest, verse, CHORUS, BRIDGE, OUTRO], 116.0, 4, 0.7, 0.0, 3);
    let s = structure(&song.audio, RATE, 4).unwrap();
    let verses: Vec<_> = s.sections.iter().filter(|s| s.name == "Verse").collect();
    assert_eq!(verses.iter().map(|v| v.bars).collect::<Vec<_>>(), [16, 16], "{}", shown(&s));
    for (verse, start) in verses.iter().zip([song.starts[0], song.starts[3]]) {
        assert!(verse.start.abs_diff(start) < (0.03 * RATE) as usize, "{}", shown(&s));
    }
}

#[test]
fn a_voice_that_never_sings_the_same_twice_changes_nothing() {
    let parts = [INTRO, VERSE, CHORUS, VERSE, CHORUS, BRIDGE, CHORUS, OUTRO];
    for (level, seed) in [(0.03, 1), (0.06, 2)] {
        let mut song = play(&parts, 104.0, 4, 0.7, 0.0, seed);
        sing(&mut song, 104.0, level, seed);
        assert_eq!(shown(&structure(&song.audio, RATE, 4).unwrap()), expected(&parts), "voice at {level}");
    }
}

#[test]
fn a_verse_that_comes_back_fuller_is_the_same_part() {
    let bare = Part { drums: false, ..VERSE };
    let parts = [INTRO, bare, CHORUS, VERSE, CHORUS, BRIDGE, CHORUS, OUTRO];
    for seed in 1..4 {
        let song = play(&parts, 104.0, 4, 0.7, 0.0, seed);
        assert_eq!(shown(&structure(&song.audio, RATE, 4).unwrap()), expected(&parts));
    }
}

#[test]
fn a_louder_chorus_over_the_chords_of_the_verse_is_its_own_part() {
    for (level, drums) in [(0.5, true), (0.6, true), (0.5, false)] {
        let verse = Part { chords: CHORUS.chords, level, drums, ..VERSE };
        let parts = [INTRO, verse, CHORUS, verse, CHORUS, BRIDGE, CHORUS, OUTRO];
        let song = play(&parts, 104.0, 4, 0.7, 0.0, 1);
        assert_eq!(shown(&structure(&song.audio, RATE, 4).unwrap()), expected(&parts), "verse at {level}");
    }
}

#[test]
fn what_always_follows_the_verse_belongs_to_it() {
    let lift = Part { chords: &[DM, EM, F, G], bars: 4, level: 0.7, ..VERSE };
    // Without drums the second time.
    let softer = Part { drums: false, ..lift };
    let parts = [INTRO, VERSE, lift, CHORUS, VERSE, softer, CHORUS, BRIDGE, CHORUS, OUTRO];
    let song = play(&parts, 112.0, 4, 0.7, 0.0, 3);
    let s = structure(&song.audio, RATE, 4).unwrap();
    assert_eq!(shown(&s), "Intro 4 | Verse 12 | Chorus 8 | Verse 12 | Chorus 8 | Bridge 8 | Chorus 8 | Outro 4");
}

#[test]
fn a_verse_is_not_completed_beyond_what_a_loop_holds() {
    let long = Part { bars: 16, ..VERSE };
    let lift = Part { chords: &[DM, EM, F, G], bars: 8, level: 0.7, ..VERSE };
    let song = play(&[long, lift, CHORUS, long, lift, CHORUS], 84.0, 4, 0.7, 0.0, 3);
    let s = structure(&song.audio, RATE, 4).unwrap();
    assert!(s.sections.iter().all(|s| s.end - s.start <= (60.0 * RATE) as usize), "{}", shown(&s));
    assert!(s.sections.len() >= 6, "{}", shown(&s));
}

#[test]
fn a_drifting_tempo_is_followed() {
    let song = play(&POP, 100.0, 4, 0.2, 0.05, 5);
    let s = structure(&song.audio, RATE, 4).unwrap();
    assert_eq!(shown(&s), expected(&POP));
    let (last, start) = (s.sections.last().unwrap(), *song.starts.last().unwrap());
    assert!((last.start as f32 - start as f32).abs() < 0.03 * RATE);
}

/// As in "Clouds": in noise, 84 BPM was once taken for 112.
#[test]
fn a_quiet_beginning_in_noise_keeps_the_tempo_and_the_first_bar() {
    let quiet = Part { bars: 16, level: 0.12, drums: false, ..VERSE };
    for (bpm, seed) in [(72.0, 3), (84.0, 1), (139.0, 2)] {
        let mut song = play(&[quiet, VERSE, CHORUS, VERSE, CHORUS], bpm, 4, 0.7, 0.0, seed);
        let mut noise = Noise(seed);
        song.audio.iter_mut().for_each(|s| *s += 0.04 * noise.next());
        let s = structure(&song.audio, RATE, 4).unwrap();
        assert!((s.bpm - bpm).abs() < 0.5, "{} instead of {bpm}", s.bpm);
        assert!(s.sections[0].start.abs_diff(song.starts[0]) < (0.03 * RATE) as usize, "{bpm}: {}", shown(&s));
    }
}

#[test]
fn a_click_before_the_song_is_not_its_beginning() {
    let mut song = play(&POP, 116.0, 4, 8.0, 0.0, 3);
    let mut noise = Noise(5);
    for at in [0.6, 5.1] {
        drum(&mut song.audio[(at * RATE) as usize..][..480], 0.0, 0.05, &mut noise);
    }
    let s = structure(&song.audio, RATE, 4).unwrap();
    assert!(s.sections[0].start.abs_diff(song.starts[0]) < (0.03 * RATE) as usize, "{}", shown(&s));
}

#[test]
fn a_beat_too_many_moves_the_bars_after_it() {
    let bpm = 100.0;
    let mut song = play(&[VERSE, CHORUS, VERSE, CHORUS], bpm, 4, 0.7, 0.0, 4);
    let (at, beat) = (song.starts[2], (60.0 / bpm * RATE) as usize);
    let again = song.audio[at - beat..at].to_vec();
    song.audio.splice(at..at, again);
    let s = structure(&song.audio, RATE, 4).unwrap();
    for start in [song.starts[0], song.starts[1], at + beat, song.starts[3] + beat] {
        let found = s.sections.iter().any(|s| s.start.abs_diff(start) < (0.03 * RATE) as usize);
        assert!(found, "nothing begins at {start}: {}", shown(&s));
    }
    assert!((s.bpm - bpm).abs() < 0.3, "{} BPM", s.bpm);
}

#[test]
fn a_waltz_without_drums_or_dynamics_is_told_apart_by_its_chords() {
    let plain = |p: Part| Part { level: 0.6, drums: false, ..p };
    let parts = [VERSE, BRIDGE, VERSE, BRIDGE].map(plain);
    let song = play(&parts, 110.0, 3, 0.5, 0.0, 6);
    let s = structure(&song.audio, RATE, 3).unwrap();
    println!("{:.1} BPM {}", s.bpm, shown(&s));
    assert_eq!(s.sections.iter().map(|s| (s.group, s.bars)).collect::<Vec<_>>(), [(0, 8), (1, 8), (0, 8), (1, 8)]);
}

#[test]
fn one_part_all_the_way_is_one_group() {
    let song = play(&[VERSE, VERSE, VERSE], 100.0, 4, 0.5, 0.0, 7);
    let s = structure(&song.audio, RATE, 4).unwrap();
    assert!(s.sections.iter().all(|s| s.group == 0 && s.name == "Verse"), "{}", shown(&s));
}

#[test]
fn silence_and_a_few_bars_have_no_structure() {
    assert_eq!(structure(&vec![0.0; 20 * RATE as usize], RATE, 4), None);
    assert_eq!(structure(&[], RATE, 4), None);
    let short = play(&[Part { bars: 2, ..VERSE }], 120.0, 4, 0.2, 0.0, 8);
    assert_eq!(structure(&short.audio, RATE, 4), None);
}
