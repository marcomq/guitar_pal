//! Voice commands as text: what the speech recognition heard → `Command`s for `[fx.control]`. Pure text in,
//! no audio, so it is tested with strings. German and English, mixed as people speak.
//!
//! ```text
//!   "Chorus"                       → Loop select Chorus (empty: record, recording: end, full: play)
//!   "Verse neu" / "record verse"   → Loop record Verse          "spiel Bridge" / "play bridge" → Loop play
//!   "lösche Solo" / "clear solo"   → Loop clear Solo            "alles löschen" / "clear all"  → Loop reset
//!   "Stop" / "halt"                → Loop stop                  "Start" / "los"                → Loop play (no slot)
//!   "Metronom aus" / "click on"    → Metronome
//!   "Blues, B-Dur, 3/4, 130 BPM"   → Song { genre, key, beats_per_bar, bpm }: the tempo for the looper
//! ```
//!
//! German note names apply with "Dur"/"Moll": H is B, B is B flat, "fis" F sharp, "es" E flat.
//!
//! Speech recognition spells as it hears ("Korus", "Strofe"), so words of four letters or more count when they
//! sound alike (Kölner Phonetik) or, from six letters, differ in one letter. Only the words that delete loops
//! must be heard exactly. In a short utterance, a word one sound off a single slot's name stands for it:
//! Parakeet hears "Chorus" as "cause" and "Verse" as "first" when there is no sentence around them.

use fx::looper::LoopSnapshot;

use crate::control::Command;
use crate::looper::{LoopAction, SYNONYMS, Slots};

/// Words that wake the grammar when `Grammar::wake` is set; Parakeet tends to write "Pal" as "Paul".
const WAKE: [&str; 3] = ["pal", "paul", "pell"];
const RECORD: [&str; 8] = ["record", "aufnehmen", "nimm", "neu", "again", "nochmal", "new", "aufnahme"];
const PLAY: [&str; 4] = ["play", "spiel", "spiele", "abspielen"];
const CLEAR: [&str; 5] = ["clear", "delete", "lösche", "löschen", "lösch"];
const ALL: [&str; 4] = ["all", "alles", "everything", "alle"];
const STOP: [&str; 4] = ["stop", "stopp", "halt", "aufhören"];
const START: [&str; 4] = ["start", "los", "go", "weiter"];
const METRONOME: [&str; 4] = ["metronome", "metronom", "click", "klick"];
const OFF: [&str; 2] = ["off", "aus"];
/// Utterances up to this many words are taken for commands, see `nearest_slot`.
const SHORT: usize = 3;
const GENRES: [&str; 16] = [
    "blues", "rock", "pop", "jazz", "funk", "reggae", "folk", "country", "metal", "ballad", "ballade", "bossa",
    "swing", "latin", "punk", "soul",
];

/// A key: `root` 0 = C … 11 = B.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub root: u8,
    pub minor: bool,
}

/// What was said about the song; whatever was not said is `None`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Song {
    pub genre: Option<String>,
    pub key: Option<Key>,
    pub beats_per_bar: Option<u32>,
    pub bpm: Option<f32>,
}

impl Song {
    /// The looper's tempo from what was said, the rest as it is now; `None` when neither was said.
    pub fn tempo_command(&self, now: &LoopSnapshot) -> Option<Command> {
        if self.bpm.is_none() && self.beats_per_bar.is_none() {
            return None;
        }
        Some(Command::LoopTempo {
            bpm: self.bpm.unwrap_or(now.bpm),
            beats_per_bar: self.beats_per_bar.unwrap_or(now.beats_per_bar),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    Command(Command),
    Song(Song),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Grammar {
    /// Only what follows "Pal" counts: against the looper reacting to talk and singing.
    pub wake: bool,
}

impl Grammar {
    /// What `text` asks for, in the order said; empty for anything else.
    pub fn parse(&self, text: &str, slots: &Slots) -> Vec<Intent> {
        let words = words(text);
        let words = if self.wake {
            match words.iter().position(|w| WAKE.contains(&w.as_str())) {
                Some(i) => &words[i + 1..],
                None => return Vec::new(),
            }
        } else {
            &words[..]
        };
        let exact = |set: &[&str]| words.iter().any(|w| set.contains(&w.as_str()));
        let has = |set: &[&str]| words.iter().any(|w| set.iter().any(|s| sounds_like(w, s)));
        let mut out = Vec::new();
        let action = if exact(&CLEAR) {
            LoopAction::Clear
        } else if has(&RECORD) {
            LoopAction::Record
        } else if has(&PLAY) {
            LoopAction::Play
        } else {
            LoopAction::Select
        };
        let mut named = slot_names(words, slots);
        if named.is_empty() && words.len() <= SHORT {
            named.extend(nearest_slot(words, slots));
        }
        for name in &named {
            out.push(Intent::Command(Command::Loop { action, slot: Some(name.clone()), late_ms: 0 }));
        }
        if named.is_empty() {
            let loop_cmd = |action| Some(Intent::Command(Command::Loop { action, slot: None, late_ms: 0 }));
            let cmd = if action == LoopAction::Clear && exact(&ALL) {
                loop_cmd(LoopAction::Reset)
            } else if has(&STOP) {
                loop_cmd(LoopAction::Stop)
            } else if has(&START) || action == LoopAction::Play {
                loop_cmd(LoopAction::Play)
            } else {
                None
            };
            out.extend(cmd);
        }
        if has(&METRONOME) {
            out.push(Intent::Command(Command::Metronome { on: !has(&OFF) }));
        }
        let song = song(words);
        if song != Song::default() {
            out.push(Intent::Song(song));
        }
        out
    }
}

/// Lower case, split at spaces and punctuation; "3/4" stays one word, "h-moll" becomes two.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '/' || c == '#'))
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

/// The slots named, longest name first where names overlap ("Verse 2" before "Verse").
fn slot_names(words: &[String], slots: &Slots) -> Vec<String> {
    let mut names: Vec<(Vec<String>, String)> = slots.names().iter().map(|n| (self::words(n), n.clone())).collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.0.len()));
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let says = |name: &[String]| {
            !name.is_empty()
                && name.len() <= words.len() - i
                && name.iter().zip(&words[i..]).all(|(n, w)| sounds_like(w, n))
        };
        let synonym = || SYNONYMS.iter().find(|s| sounds_like(&words[i], s.0)).and_then(|s| slots.find(s.1));
        if let Some((len, name)) = names.iter().find(|n| says(&n.0)).map(|n| (n.0.len(), &n.1)) {
            out.push(name.clone());
            i += len;
        } else if let Some(s) = slots.find(&words[i]).or_else(synonym) {
            out.push(slots.names()[s].clone());
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

/// The one slot whose name is a sound off a word (Kölner Phonetik, one digit apart), if only one is. Names of
/// fewer than three sounds and the command words take no part: too much would match.
fn nearest_slot(words: &[String], slots: &Slots) -> Option<String> {
    let commands = [&RECORD[..], &PLAY, &CLEAR, &ALL, &STOP, &START, &METRONOME, &OFF];
    let is_command = |w: &str| commands.iter().any(|set| set.iter().any(|s| sounds_like(w, s)));
    let names = slots.names().iter().filter(|n| !n.contains(' ')).map(|n| (n.to_lowercase(), n.as_str()));
    let synonyms =
        SYNONYMS.iter().filter_map(|s| slots.find(s.1).map(|i| (s.0.to_string(), slots.names()[i].as_str())));
    let candidates: Vec<(String, &str)> =
        names.chain(synonyms).map(|(w, n)| (cologne(&w), n)).filter(|(c, _)| c.len() >= 3).collect();
    let mut best: Option<(usize, &str)> = None;
    let mut tie = false;
    for w in words.iter().filter(|w| w.chars().count() >= 4 && w.chars().all(char::is_alphabetic) && !is_command(w)) {
        let code = cologne(w);
        for (c, name) in &candidates {
            let d = edits(&code, c);
            match best {
                _ if d > 1 => {}
                Some((bd, bn)) if d == bd && bn != *name => tie = true,
                Some((bd, _)) if d >= bd => {}
                _ => (best, tie) = (Some((d, *name)), false),
            }
        }
    }
    best.filter(|_| !tie).map(|(_, n)| n.to_string())
}

/// `word` as heard is `target`: the same, or alike as described at the top.
fn sounds_like(word: &str, target: &str) -> bool {
    if word == target {
        return true;
    }
    let (w, t) = (word.chars().count(), target.chars().count());
    if w < 4 || t < 4 || !word.chars().all(char::is_alphabetic) || !target.chars().all(char::is_alphabetic) {
        return false;
    }
    let code = cologne(word);
    (code.len() >= 2 && code == cologne(target)) || (w >= 6 && t >= 6 && edits(word, target) <= 1)
}

/// The Kölner Phonetik code of a lower-case word: letters that sound alike in German get the same digit.
fn cologne(word: &str) -> String {
    let c: Vec<char> = word.chars().collect();
    let mut raw = String::new();
    for (i, &ch) in c.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| c[j]);
        let next = c.get(i + 1).copied();
        let code = match ch {
            'a' | 'e' | 'i' | 'j' | 'o' | 'u' | 'y' | 'ä' | 'ö' | 'ü' => "0",
            'b' => "1",
            'p' if next == Some('h') => "3",
            'p' => "1",
            'd' | 't' if matches!(next, Some('c' | 's' | 'z' | 'ß')) => "8",
            'd' | 't' => "2",
            'f' | 'v' | 'w' => "3",
            'g' | 'k' | 'q' => "4",
            'c' if i == 0 && matches!(next, Some('a' | 'h' | 'k' | 'l' | 'o' | 'q' | 'r' | 'u' | 'x')) => "4",
            'c' if i > 0
                && matches!(next, Some('a' | 'h' | 'k' | 'o' | 'q' | 'u' | 'x'))
                && !matches!(prev, Some('s' | 'z')) =>
            {
                "4"
            }
            'c' | 's' | 'z' | 'ß' => "8",
            'x' if matches!(prev, Some('c' | 'k' | 'q')) => "8",
            'x' => "48",
            'l' => "5",
            'm' | 'n' => "6",
            'r' => "7",
            _ => "",
        };
        raw.push_str(code);
    }
    let mut out = String::new();
    for (i, d) in raw.chars().enumerate() {
        if out.ends_with(d) || (d == '0' && i > 0) {
            continue;
        }
        out.push(d);
    }
    out
}

/// Levenshtein distance.
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1).min(row[j] + 1).min(diag + usize::from(ca != cb));
            diag = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

fn song(words: &[String]) -> Song {
    let mut song = Song { genre: words.iter().find(|w| GENRES.contains(&w.as_str())).cloned(), ..Song::default() };
    for (i, w) in words.iter().enumerate() {
        let next = words.get(i + 1).map(String::as_str);
        let bpm = match w.as_str() {
            "bpm" => i.checked_sub(1).and_then(|end| number_ending_at(words, end)),
            "tempo" => number_starting_at(words, i + 1),
            _ => None,
        };
        song.bpm = song.bpm.or(bpm.filter(|b| (30..=300).contains(b)).map(|b| b as f32));
        song.beats_per_bar = song.beats_per_bar.or(meter(w, next));
        song.key = song.key.or(key(words, i));
    }
    song
}

/// The longest number that ends at `words[end]` ("one hundred and thirty", "hundert dreißig", "130").
fn number_ending_at(words: &[String], end: usize) -> Option<u32> {
    (end.saturating_sub(4)..=end).find_map(|start| number_of(&words[start..=end]))
}

fn number_starting_at(words: &[String], start: usize) -> Option<u32> {
    (1..=5).rev().find_map(|len| words.get(start..start + len).and_then(number_of))
}

/// `words` as exactly one number: [one..nine] hundred [and] [tens] [ones], or a single number word.
fn number_of(words: &[String]) -> Option<u32> {
    let value = |w: &String| match number(w) {
        Some(Num::Value(v)) => Some(v),
        _ => None,
    };
    let mut rest = words;
    let mut total = 0;
    if let Some(h) = words.iter().position(|w| matches!(number(w), Some(Num::Hundred))) {
        total = match &words[..h] {
            [] => 100,
            [m] => value(m).filter(|m| (1..10).contains(m))? * 100,
            _ => return None,
        };
        rest = &words[h + 1..];
        if rest.first().is_some_and(|w| is_joiner(w)) {
            rest = &rest[1..];
        }
    }
    let below_hundred = match rest {
        [] if total > 0 => 0,
        [w] => value(w)?,
        [tens, ones] => {
            let (t, o) = (value(tens)?, value(ones)?);
            if t >= 20 && t % 10 == 0 && t < 100 && (1..10).contains(&o) { t + o } else { return None }
        }
        _ => return None,
    };
    if total > 0 && below_hundred >= 100 {
        return None;
    }
    Some(total + below_hundred)
}

fn is_joiner(w: &str) -> bool {
    w == "and" || w == "und"
}

enum Num {
    Value(u32),
    Hundred,
}

const ONES_EN: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS_EN: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
const ONES_DE: [&str; 20] = [
    "null",
    "eins",
    "zwei",
    "drei",
    "vier",
    "fünf",
    "sechs",
    "sieben",
    "acht",
    "neun",
    "zehn",
    "elf",
    "zwölf",
    "dreizehn",
    "vierzehn",
    "fünfzehn",
    "sechzehn",
    "siebzehn",
    "achtzehn",
    "neunzehn",
];
const TENS_DE: [&str; 10] =
    ["", "", "zwanzig", "dreißig", "vierzig", "fünfzig", "sechzig", "siebzig", "achtzig", "neunzig"];

fn number(w: &str) -> Option<Num> {
    if let Ok(v) = w.parse() {
        return Some(Num::Value(v));
    }
    if w == "hundred" || w == "hundert" {
        return Some(Num::Hundred);
    }
    let pos = |list: &[&str], w: &str| list.iter().position(|x| *x == w).map(|v| v as u32);
    if let Some(v) = pos(&ONES_EN, w).or_else(|| pos(&TENS_EN[2..], w).map(|t| (t + 2) * 10)) {
        return Some(Num::Value(v));
    }
    german(w).map(Num::Value)
}

/// German numbers are one word: "hundertdreißig", "einhundertfünfundzwanzig", "neunzig", "ein".
fn german(w: &str) -> Option<u32> {
    if let Some((left, right)) = w.split_once("hundert") {
        let h = match left {
            "" | "ein" => 1,
            l => german(l).filter(|&v| v < 10)?,
        };
        let rest = if right.is_empty() { 0 } else { german(right.trim_start_matches("und"))? };
        return Some(h * 100 + rest);
    }
    let pos = |list: &[&str], w: &str| list.iter().position(|x| *x == w).map(|v| v as u32);
    if w == "ein" || w == "eine" {
        return Some(1);
    }
    if let Some(v) = pos(&ONES_DE, w).or_else(|| pos(&TENS_DE, w).filter(|&t| t >= 2).map(|t| t * 10)) {
        return Some(v);
    }
    let (one, ten) = w.split_once("und")?;
    let one = if one == "ein" { 1 } else { pos(&ONES_DE[1..10], one)? + 1 };
    Some(pos(&TENS_DE, ten).filter(|&t| t >= 2)? * 10 + one)
}

/// "3/4", "6/8", "dreiviertel", "drei viertel", "three four", "waltz": the beats of a bar.
fn meter(w: &str, next: Option<&str>) -> Option<u32> {
    let beats = |n: u32| (1..=16).contains(&n).then_some(n);
    if let Some((n, d)) = w.split_once('/') {
        let (n, d) = (n.parse().ok()?, d.parse::<u32>().ok()?);
        return matches!(d, 2 | 4 | 8 | 16).then(|| beats(n)).flatten();
    }
    if w == "walzer" || w == "waltz" {
        return Some(3);
    }
    for unit in ["viertel", "achtel"] {
        if let Some(n) = w.strip_suffix(unit).filter(|n| !n.is_empty()) {
            return german(n).and_then(beats);
        }
    }
    let value = |w: &str| match number(w) {
        Some(Num::Value(v)) => Some(v),
        _ => None,
    };
    match next {
        Some("viertel" | "achtel" | "four" | "eight") if w.parse::<u32>().is_err() => value(w).and_then(beats),
        _ => None,
    }
}

/// A note name followed by "major"/"minor"/"dur"/"moll" at `words[i]`, or "B flat major" and the like.
fn key(words: &[String], i: usize) -> Option<Key> {
    let w = words[i].as_str();
    let (mut accidental, mut j) = (0i8, i + 1);
    match words.get(j).map(String::as_str) {
        Some("sharp") => (accidental, j) = (1, j + 1),
        Some("flat") => (accidental, j) = (-1, j + 1),
        _ => {}
    }
    let (german, minor) = match words.get(j).map(String::as_str) {
        Some("dur") => (true, false),
        Some("moll") => (true, true),
        Some("major" | "maj") => (false, false),
        Some("minor") => (false, true),
        _ => return None,
    };
    let natural = |c: char| ["c", "d", "e", "f", "g", "a", "b"].iter().position(|n| n.starts_with(c));
    let semis = [0u8, 2, 4, 5, 7, 9, 11];
    let root = if german {
        match w {
            "h" => 11,
            "b" => 10,
            "es" => 3,
            "as" => 8,
            _ => {
                let (base, acc) = if let Some(b) = w.strip_suffix("is") {
                    (b, 1)
                } else if let Some(b) = w.strip_suffix("es") {
                    (b, -1)
                } else {
                    (w, 0)
                };
                let n = natural(base.chars().next()?).filter(|_| base.len() == 1)?;
                (semis[n] as i8 + acc).rem_euclid(12) as u8
            }
        }
    } else {
        let mut chars = w.chars();
        let n = natural(chars.next()?)?;
        let acc = match chars.as_str() {
            "" => 0,
            "#" => 1,
            "b" => -1,
            _ => return None,
        };
        (semis[n] as i8 + acc + accidental).rem_euclid(12) as u8
    };
    Some(Key { root, minor })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Vec<Intent> {
        Grammar::default().parse(text, &Slots::default())
    }

    fn lp(action: LoopAction, slot: Option<&str>) -> Intent {
        Intent::Command(Command::Loop { action, slot: slot.map(String::from), late_ms: 0 })
    }

    #[test]
    fn slot_names_and_what_to_do_with_them() {
        assert_eq!(parse("Chorus."), [lp(LoopAction::Select, Some("Chorus"))]);
        assert_eq!(parse("Strophe neu"), [lp(LoopAction::Record, Some("Verse"))]);
        assert_eq!(parse("Spiel die Bridge"), [lp(LoopAction::Play, Some("Bridge"))]);
        assert_eq!(parse("clear the solo"), [lp(LoopAction::Clear, Some("Solo"))]);
        assert_eq!(parse("Loop 7"), [lp(LoopAction::Select, Some("Loop 7"))]);
        let mut slots = Slots::default();
        slots.rename(5, "Verse 2");
        assert_eq!(
            Grammar::default().parse("Verse 2, dann Verse", &slots),
            [lp(LoopAction::Select, Some("Verse 2")), lp(LoopAction::Select, Some("Verse"))]
        );
    }

    #[test]
    fn words_count_when_they_sound_alike() {
        assert_eq!(cologne("chorus"), cologne("korus"));
        assert_eq!(cologne("strophe"), cologne("strofe"));
        assert_eq!(cologne("müller"), "657");
        assert_eq!(parse("Korus spielen."), [lp(LoopAction::Play, Some("Chorus"))]);
        assert_eq!(parse("Course"), [lp(LoopAction::Select, Some("Chorus"))]);
        assert_eq!(parse("Strofe aufnemen"), [lp(LoopAction::Record, Some("Verse"))]);
        assert_eq!(parse("cause"), [lp(LoopAction::Select, Some("Chorus"))]);
        assert_eq!(parse("First."), [lp(LoopAction::Select, Some("Verse"))]);
        assert_eq!(parse("first spielen"), [lp(LoopAction::Play, Some("Verse"))]);
        assert_eq!(parse("This is the first time"), []);
        assert_eq!(parse("Metronome aus"), [Intent::Command(Command::Metronome { on: false })]);
        assert_eq!(parse("Alle loschen"), [], "deleting needs the exact words");
        assert_eq!(parse("Wir sind schon fertig"), []);
    }

    #[test]
    fn transport_and_metronome() {
        assert_eq!(parse("Stopp!"), [lp(LoopAction::Stop, None)]);
        assert_eq!(parse("Los geht's"), [lp(LoopAction::Play, None)]);
        assert_eq!(parse("Alles löschen"), [lp(LoopAction::Reset, None)]);
        assert_eq!(parse("Metronom aus"), [Intent::Command(Command::Metronome { on: false })]);
        assert_eq!(parse("click on"), [Intent::Command(Command::Metronome { on: true })]);
        assert_eq!(parse("Ich glaube, das war schön"), []);
    }

    #[test]
    fn a_song_said_in_german_and_in_english() {
        let blues = Song {
            genre: Some("blues".into()),
            key: Some(Key { root: 11, minor: false }),
            beats_per_bar: Some(3),
            bpm: Some(130.0),
        };
        assert_eq!(parse("Blues, H-Dur, 3/4 Takt, 130 BPM"), [Intent::Song(blues.clone())]);
        assert_eq!(parse("Blues in B major, three four, one hundred and thirty BPM"), [Intent::Song(blues)]);
        let s = |t| match parse(t).pop() {
            Some(Intent::Song(s)) => s,
            other => panic!("{other:?}"),
        };
        assert_eq!(s("B-Dur").key, Some(Key { root: 10, minor: false }));
        assert_eq!(s("fis-moll").key, Some(Key { root: 6, minor: true }));
        assert_eq!(s("Es-Dur").key, Some(Key { root: 3, minor: false }));
        assert_eq!(s("B flat minor").key, Some(Key { root: 10, minor: true }));
        assert_eq!(s("hundertfünfundzwanzig bpm").bpm, Some(125.0));
        assert_eq!(s("Tempo neunzig").bpm, Some(90.0));
        assert_eq!(s("Dreiviertel").beats_per_bar, Some(3));
        assert_eq!(s("sechs achtel").beats_per_bar, Some(6));
    }

    #[test]
    fn the_wake_word_gates_and_the_tempo_fills_in() {
        let g = Grammar { wake: true };
        let slots = Slots::default();
        assert_eq!(g.parse("Chorus", &slots), []);
        assert_eq!(g.parse("Paul, Chorus", &slots), [lp(LoopAction::Select, Some("Chorus"))]);
        let now = LoopSnapshot { bpm: 120.0, beats_per_bar: 4, ..LoopSnapshot::default() };
        let song = Song { bpm: Some(90.0), ..Song::default() };
        assert_eq!(song.tempo_command(&now), Some(Command::LoopTempo { bpm: 90.0, beats_per_bar: 4 }));
        assert_eq!(Song::default().tempo_command(&now), None);
    }
}
