//! An imported song as parts for the looper: every different section once, and the arrangement that plays them
//! as the song did.

use std::path::Path;

use fx::clock::BarClock;
use fx::looper::{MAX_BARS, SLOTS, SONG_PARTS, seam_frames};

use super::{Import, Part, Sheet};
use crate::looper::DEFAULT_NAMES;
use crate::song::{self, SavedLoop, Song, err};
use crate::{Error, Result};

const MAX_SECONDS: f64 = 60.0;
/// A part is brought to the song's average tempo as a tape would be: this much is not heard as out of tune.
const MAX_STRETCH: f64 = 0.02;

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
        if plan.slots.len() > SLOTS {
            return Err(format!("There are {} different parts; the looper holds {SLOTS}.", plan.slots.len()));
        }
        if plan.song.len() > SONG_PARTS {
            return Err(format!("The song has {} sections; an arrangement holds {SONG_PARTS}.", plan.song.len()));
        }
        Ok(plan)
    }

    fn check(&self, s: &Part) -> std::result::Result<(), String> {
        let seconds = s.end_s - s.start_s;
        if s.bars == 0 || self.bpm <= 0.0 {
            return Err("No bars were found in this song.".into());
        }
        let even = (s.bars * self.beats_per_bar) as f64 * 60.0 / self.bpm as f64;
        if s.bars as u64 > MAX_BARS || seconds.max(even) > MAX_SECONDS {
            return Err(format!("{} is too long for a part: at most {MAX_BARS} bars and {MAX_SECONDS} s.", s.name));
        }
        if (seconds / even - 1.0).abs() > MAX_STRETCH {
            return Err(format!("The tempo changes too much in {}.", s.name));
        }
        Ok(())
    }
}

impl Import {
    /// Writes the parts as the song `name` in `dir`, for `Guitar::load_song`; the arrangement as (slot, times).
    pub fn write_parts(&self, dir: &Path, name: &str) -> Result<Vec<(usize, u32)>> {
        let plan = self.sheet.plan().map_err(Error::Song)?;
        let folder = song::folder(dir, name)?;
        if folder.exists() {
            return Err(err(format!("{name:?} already exists")));
        }
        let names = slot_names(plan.slots.iter().map(|&s| self.sheet.sections[s].name.as_str()));
        let (mut loops, mut audio) = (Vec::new(), Vec::new());
        for (slot, &section) in plan.slots.iter().enumerate() {
            let part = &self.sheet.sections[section];
            if part.end_s > self.seconds() + 0.1 {
                return Err(err(format!("{} ends after the song", part.name)));
            }
            audio.push(self.cut(part));
            loops.push(SavedLoop { slot, bars: part.bars, file: song::file_name(slot, &names[slot]), gain: 1.0 });
        }
        let song = Song {
            bpm: self.sheet.bpm,
            beats_per_bar: self.sheet.beats_per_bar,
            rate: self.rate,
            names: names.to_vec(),
            loops,
        };
        let audio: Vec<&[f32]> = audio.iter().map(Vec::as_slice).collect();
        song::write(&folder, &song, &audio)?;
        Ok(plan.song)
    }

    /// The section at exactly its bars of the song's tempo, and what follows it for the loop's seam.
    fn cut(&self, part: &Part) -> Vec<f32> {
        let span = self.span(part);
        let rate = self.rate as f32;
        let bar = BarClock::new(rate, self.sheet.bpm, self.sheet.beats_per_bar).samples_per_bar() as usize;
        let (length, seam) = (part.bars as usize * bar, seam_frames(rate) as usize);
        let played = span.end - span.start;
        let mut stereo: Vec<f32> =
            self.audio[2 * span.start..].iter().take(2 * (played + 2 * seam)).map(|&s| s as f32 / 32_768.0).collect();
        stereo.resize(2 * (played + 2 * seam), 0.0);
        let mut cut = song::resample(&stereo, played as u32, length as u32);
        cut.resize(2 * (length + seam), 0.0);
        cut
    }
}

/// A different name for every slot: "Verse", "Verse 2", ..., and default names for the empty ones.
fn slot_names<'a>(parts: impl Iterator<Item = &'a str>) -> [String; SLOTS] {
    let mut names: Vec<String> = Vec::new();
    let free = |names: &[String], n: &str| names.iter().all(|x| x.to_lowercase() != n.to_lowercase());
    let spare = (1..=SLOTS).map(|k| format!("Loop {k}"));
    let rest: Vec<String> = DEFAULT_NAMES.iter().map(|n| n.to_string()).chain(spare).collect();
    for part in parts.take(SLOTS) {
        let numbered = (1..).map(|k| if k == 1 { part.to_string() } else { format!("{part} {k}") });
        names.extend(numbered.into_iter().find(|n| free(&names, n)));
    }
    for name in rest {
        if names.len() < SLOTS && free(&names, &name) {
            names.push(name);
        }
    }
    std::array::from_fn(|i| names[i].clone())
}
