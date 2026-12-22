//! Finds how a finished song is built: its beat, its bars, and its sections (verse, chorus, bridge, ...).
//!
//! ```text
//!   song (mono) ──► per hop: onsets, chroma, loudness (features)
//!     beat       the lag the onsets repeat at, then the best path of beats through them: follows a drifting tempo
//!     bars       every nth beat, where chords change and strums are loudest; now and then a beat more or less
//!     sections   where the bars before differ from the bars after, preferring lengths of 4 and 8 bars
//!                a passage that comes back is cut at the same bars each time
//!     groups     sections whose bars match one by one are the same part
//!     verse      what always follows it belongs to it
//!     names      the loudest part that comes back is the chorus, another one the verse, a single one the bridge
//! ```
//!
//! The names are guesses for the player to correct. Runs off the audio thread: it allocates.

mod beats;
mod sections;
#[cfg(test)]
mod tests;

use crate::features::features;

/// Shorter than this, there is no structure to find.
const MIN_BARS: usize = 4;
/// A part does not grow beyond this when what follows it is joined to it.
const MAX_PART_BARS: f32 = 32.0;
const MAX_PART_S: f32 = 58.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// Samples of the song, on downbeats.
    pub start: usize,
    pub end: usize,
    pub bars: u32,
    /// Sections of one group are the same part.
    pub group: usize,
    /// "Verse", "Chorus", ...: one name per group.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Structure {
    /// On average, leaving out bars with a beat too many or too few.
    pub bpm: f32,
    pub beats_per_bar: u32,
    /// One after another, without gaps.
    pub sections: Vec<Section>,
}

/// The structure of `song` (mono); `None` without a beat or when it is only a few bars long.
pub fn structure(song: &[f32], rate: f32, beats_per_bar: u32) -> Option<Structure> {
    let f = features(song, rate);
    let beats = beats::track(&f)?;
    let meter = beats_per_bar.max(1) as usize;
    let downbeats = beats::downbeats(&f, &beats, meter);
    let bars = downbeats.len().checked_sub(1).filter(|&bars| bars >= MIN_BARS)?;
    let described = sections::describe_bars(&f, song, &downbeats);
    let mut bounds = sections::boundaries(&described);
    let mut groups = sections::groups(&described, &bounds);
    let seconds = (downbeats[bars] - downbeats[0]) * f.hop / rate;
    let most = (MAX_PART_S * bars as f32 / seconds).min(MAX_PART_BARS) as usize;
    sections::complete_verse(&described, &mut bounds, &mut groups, most);
    let names = sections::names(&described, &bounds, &groups);

    let at = |bar: usize| beats::attack(&f.envelope, downbeats[bar] * f.hop, rate).min(song.len());
    let sections: Vec<Section> = bounds
        .windows(2)
        .zip(groups.iter().zip(names))
        .map(|(b, (&group, name))| Section { start: at(b[0]), end: at(b[1]), bars: (b[1] - b[0]) as u32, group, name })
        .collect();
    Some(Structure { bpm: beats::tempo(&f, &beats, &downbeats, meter), beats_per_bar: meter as u32, sections })
}
