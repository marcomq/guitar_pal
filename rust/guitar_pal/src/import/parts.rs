//! An imported song as loops for the looper: whole as a single one, or every different section once, with the
//! arrangement that plays them as the song did.

use std::ops::Range;
use std::path::Path;

use fx::clock::BarClock;
use fx::looper::{SLOTS, SONG_PARTS, seam_frames};

use super::stretch::{REACH, stretch};
use super::{Import, Part, Sheet, WHOLE};
use crate::looper::DEFAULT_NAMES;
use crate::song::{self, SavedLoop, Song, err};
use crate::{Error, Result};

/// A part is brought to the song's average tempo as a tape would be: this much is not heard as out of tune.
const MAX_TAPE: f64 = 0.02;
/// Beyond that it keeps its pitch. Players drift, and 4 bars with a beat too many are 6 % off.
const MAX_STRETCH: f64 = 0.08;
/// About -50 dB: what is softer before and after a song is no part of it.
const SILENCE: u16 = 100;
/// A song that starts or ends this close to a bar line is not filled up with another bar.
const NEAR_S: f32 = 0.1;
/// About the tempo a song gets when no beat was found.
const NO_BEAT_BPM: f64 = 120.0;

/// Which section each slot takes its loop from, and the song as (slot, times).
#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    pub(super) slots: Vec<usize>,
    pub(super) song: Vec<(usize, u32)>,
}

impl Sheet {
    /// Why the song can't become parts, for the player; `None` when it can.
    pub fn parts_problem(&self) -> Option<String> {
        self.plan().err()
    }

    pub(super) fn plan(&self) -> std::result::Result<Plan, String> {
        let plan = self.lay_out()?;
        if plan.slots.len() > SLOTS {
            return Err(format!(
                "There are {} different parts; the looper holds {SLOTS}. Join some, or give them the same name.",
                plan.slots.len()
            ));
        }
        if plan.song.len() > SONG_PARTS {
            return Err(format!("The song has {} sections; an arrangement holds {SONG_PARTS}.", plan.song.len()));
        }
        Ok(plan)
    }

    /// While there are more parts than slots, joins neighbours that come only once, the shortest first.
    pub(super) fn join_until_it_fits(&mut self) {
        while self.lay_out().is_ok_and(|plan| plan.slots.len() > SLOTS) {
            let once = |p: &Part| self.sections.iter().filter(|s| s.name == p.name).count() == 1;
            let joined = |k: usize| {
                let (a, b) = (&self.sections[k], &self.sections[k + 1]);
                Part { end_s: b.end_s, bars: a.bars + b.bars, ..a.clone() }
            };
            let fits =
                |&k: &usize| once(&self.sections[k]) && once(&self.sections[k + 1]) && self.check(&joined(k)).is_ok();
            let Some(k) = (0..self.sections.len() - 1).filter(fits).min_by_key(|&k| joined(k).bars) else { return };
            self.sections[k] = joined(k);
            self.sections.remove(k + 1);
        }
    }

    /// The parts and their order, however many there are.
    fn lay_out(&self) -> std::result::Result<Plan, String> {
        let mut plan = Plan { slots: Vec::new(), song: Vec::new() };
        for (i, s) in self.sections.iter().enumerate() {
            // One that is twice as long as the first of its name is that part played twice.
            let fits = |&slot: &usize| {
                let first = &self.sections[plan.slots[slot]];
                first.name == s.name && first.bars > 0 && s.bars.is_multiple_of(first.bars)
            };
            let slot = (0..plan.slots.len()).find(fits).unwrap_or(plan.slots.len());
            if slot == plan.slots.len() {
                self.check(s)?;
                plan.slots.push(i);
            }
            let times = s.bars / self.sections[plan.slots[slot]].bars;
            match plan.song.last_mut() {
                Some((last, n)) if *last == slot => *n += times,
                _ => plan.song.push((slot, times)),
            }
        }
        Ok(plan)
    }

    fn check(&self, s: &Part) -> std::result::Result<(), String> {
        let seconds = s.end_s - s.start_s;
        if s.bars == 0 || self.bpm <= 0.0 {
            return Err("No bars were found in this song.".into());
        }
        let even = (s.bars * self.beats_per_bar) as f64 * 60.0 / self.bpm as f64;
        if (seconds / even - 1.0).abs() > MAX_STRETCH {
            return Err(format!("The tempo changes too much in {}.", s.name));
        }
        Ok(())
    }
}

impl Import {
    /// Writes the whole song as a single loop, the song `name` in `dir`, for `Guitar::load_song`; the arrangement
    /// as (slot, times).
    pub fn write_whole(&self, dir: &Path, name: &str) -> Result<Vec<(usize, u32)>> {
        let (clock, bars, audio) = self.whole();
        self.write(dir, name, clock.bpm, [WHOLE].into_iter(), &[(bars, audio)])?;
        Ok(vec![(0, 1)])
    }

    /// As `write_whole`, with a loop for every different section.
    pub fn write_parts(&self, dir: &Path, name: &str) -> Result<Vec<(usize, u32)>> {
        let plan = self.sheet.plan().map_err(Error::Song)?;
        let parts: Vec<&Part> = plan.slots.iter().map(|&s| &self.sheet.sections[s]).collect();
        if let Some(part) = parts.iter().find(|p| p.end_s > self.seconds() + 0.1) {
            return Err(err(format!("{} ends after the song", part.name)));
        }
        let loops: Vec<_> = parts.iter().map(|p| (p.bars, self.cut(p))).collect();
        self.write(dir, name, self.sheet.bpm, parts.iter().map(|p| p.name.as_str()), &loops)?;
        Ok(plan.song)
    }

    /// `loops` are the bars and the audio of each slot in use, `parts` their names.
    fn write<'a>(
        &self,
        dir: &Path,
        name: &str,
        bpm: f32,
        parts: impl Iterator<Item = &'a str>,
        loops: &[(u32, Vec<f32>)],
    ) -> Result<()> {
        let folder = song::folder(dir, name)?;
        if folder.exists() {
            return Err(err(format!("{name:?} already exists")));
        }
        let names = slot_names(parts);
        let saved = |(slot, &(bars, _)): (usize, &(u32, Vec<f32>))| SavedLoop {
            slot,
            bars,
            file: song::file_name(slot, &names[slot]),
            gain: 1.0,
        };
        let song = Song {
            bpm,
            beats_per_bar: self.sheet.beats_per_bar,
            rate: self.rate,
            names: names.to_vec(),
            loops: loops.iter().enumerate().map(saved).collect(),
        };
        let audio: Vec<&[f32]> = loops.iter().map(|(_, pcm)| pcm.as_slice()).collect();
        song::write(&folder, &song, &audio)
    }

    /// The song as it was played, on its own bar lines: what comes before the first and after the last one is
    /// filled up with silence to whole bars.
    fn whole(&self) -> (BarClock, u32, Vec<f32>) {
        let (rate, meter) = (self.rate as f32, self.sheet.beats_per_bar);
        let sound = self.sound();
        let sections = &self.sheet.sections;
        let mut bars: u32 = sections.iter().map(|s| s.bars).sum();
        let mut grid = sound.clone();
        if let (Some(first), Some(last), true) = (sections.first(), sections.last(), bars > 0) {
            grid = self.frame(first.start_s)..self.frame(last.end_s);
        } else {
            let beats = sound.len() as f64 / self.rate as f64 * NO_BEAT_BPM / 60.0;
            bars = (beats / meter as f64).round().max(1.0) as u32;
        }
        let bpm = (bars * meter) as f64 * 60.0 * self.rate as f64 / grid.len().max(1) as f64;
        let clock = BarClock::new(rate, bpm as f32, meter);

        let (bar, near) = (clock.samples_per_bar() as usize, (NEAR_S * rate) as usize);
        let start = if grid.start.abs_diff(sound.start) < near { sound.start } else { grid.start };
        let before = start.saturating_sub(sound.start).div_ceil(bar);
        let after = sound.end.saturating_sub(start + near).div_ceil(bar).max(1);
        let length = (before + after) * bar + seam_frames(rate) as usize;
        let lead = (before * bar).saturating_sub(start);
        let from = start.saturating_sub(before * bar);
        let mut audio = vec![0.0; 2 * lead];
        audio.extend(self.audio[2 * from..].iter().map(|&s| s as f32 / 32_768.0));
        audio.resize(2 * length, 0.0);
        (clock, (before + after) as u32, audio)
    }

    /// The frames from the first to the last that is not silent; all of them when none is.
    fn sound(&self) -> Range<usize> {
        let loud = |s: &i16| s.unsigned_abs() > SILENCE;
        let first = self.audio.iter().position(loud).unwrap_or(0) / 2;
        let last = self.audio.iter().rposition(loud).unwrap_or(self.audio.len().saturating_sub(1)) / 2;
        first..last + 1
    }

    /// The section at exactly its bars of the song's tempo, and what follows it for the loop's seam.
    fn cut(&self, part: &Part) -> Vec<f32> {
        let span = self.span(part);
        let rate = self.rate as f32;
        let bar = BarClock::new(rate, self.sheet.bpm, self.sheet.beats_per_bar).samples_per_bar() as usize;
        let (length, seam) = (part.bars as usize * bar, seam_frames(rate) as usize);
        let played = span.end - span.start;
        let taken = played + 2 * seam + REACH;
        let mut stereo: Vec<f32> =
            self.audio[2 * span.start..].iter().take(2 * taken).map(|&s| s as f32 / 32_768.0).collect();
        stereo.resize(2 * taken, 0.0);
        let mut cut = if (played as f64 / length as f64 - 1.0).abs() > MAX_TAPE {
            stretch(&stereo, played, length, length + seam)
        } else {
            song::resample(&stereo, played as u32, length as u32)
        };
        cut.resize(2 * (length + seam), 0.0);
        cut
    }
}

/// A different name for every slot: "Verse", "Verse 2", ..., and default names for the empty ones.
pub(super) fn slot_names<'a>(parts: impl Iterator<Item = &'a str>) -> [String; SLOTS] {
    let mut names: Vec<String> = Vec::new();
    let free = |names: &[String], n: &str| names.iter().all(|x| x.to_lowercase() != n.to_lowercase());
    let spare = (1..=SLOTS).map(|k| format!("Loop {k}"));
    let rest: Vec<String> = DEFAULT_NAMES.iter().map(|n| n.to_string()).chain(spare).collect();
    for part in parts.take(SLOTS) {
        // A second "Bridge 2" is "Bridge 3", not "Bridge 2 2".
        let base = part.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
        let base = if base.is_empty() { part } else { base };
        let numbered = (1..).map(|k| if k == 1 { part.to_string() } else { format!("{base} {k}") });
        names.extend(numbered.into_iter().find(|n| free(&names, n)));
    }
    for name in rest {
        if names.len() < SLOTS && free(&names, &name) {
            names.push(name);
        }
    }
    std::array::from_fn(|i| names[i].clone())
}
