//! The parts of a finished song (verse, chorus, bridge, ...) from a WAV or MP3 file, for Guitar Pal's import, for
//! the command line (`main.rs`), and as locators in an Ableton Live Set.
//!
//! `structure` does the analysis. Without the feature `files`, only that and what it is built on is there.

#[cfg(feature = "files")]
pub mod ableton;
pub mod chord;
#[cfg(feature = "files")]
mod decode;
pub mod features;
pub mod rhythm;
pub mod structure;

#[cfg(feature = "files")]
pub use decode::{decode, read_wav};

#[cfg(feature = "files")]
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(String);

#[cfg(feature = "files")]
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(feature = "files")]
fn err(message: impl std::fmt::Display) -> Error {
    Error(message.to_string())
}

/// A section as it is shown and may be renamed; sections of one name are the same part.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "files", derive(serde::Serialize))]
pub struct Part {
    pub name: String,
    /// Sections that sound the same have the same number.
    pub group: usize,
    pub start_s: f64,
    pub end_s: f64,
    /// 0 when no bars were found.
    pub bars: u32,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "files", derive(serde::Serialize))]
pub struct Parts {
    /// On average: players drift.
    pub bpm: f32,
    pub beats_per_bar: u32,
    /// One after another, without gaps.
    pub parts: Vec<Part>,
}

/// The parts of `stereo` (interleaved), or `None` when no beat was found. Takes seconds.
pub fn find(stereo: &[f32], rate: u32, beats_per_bar: u32) -> Option<Parts> {
    let mono: Vec<f32> = stereo.as_chunks::<2>().0.iter().map(|[l, r]| 0.5 * (l + r)).collect();
    let found = structure::structure(&mono, rate as f32, beats_per_bar)?;
    let seconds = |frame: usize| frame as f64 / rate as f64;
    let part = |s: structure::Section| Part {
        name: s.name,
        group: s.group,
        start_s: seconds(s.start),
        end_s: seconds(s.end),
        bars: s.bars,
    };
    Some(Parts {
        bpm: found.bpm,
        beats_per_bar: found.beats_per_bar,
        parts: found.sections.into_iter().map(part).collect(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_meter_of_no_beats_is_reported_as_it_was_used() {
        // A click every half second.
        let click = |i: usize| if i % 4_000 < 200 { 0.8 * (i as f32 * 0.7).sin() } else { 0.0 };
        let stereo: Vec<f32> = (0..8_000 * 40).flat_map(|i| [click(i), click(i)]).collect();
        assert_eq!(super::find(&stereo, 8_000, 0).unwrap().beats_per_bar, 1);
    }
}

#[cfg(all(doctest, feature = "files"))]
#[doc = include_str!("../README.md")]
struct Readme;
