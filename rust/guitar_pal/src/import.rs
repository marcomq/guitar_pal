//! A finished song from a WAV or MP3 file: decoded, with its sections found (`song_parts`), and turned into
//! loops for the looper: the whole song as one, or every different section.

mod parts;
mod stretch;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;

use fx::backing::{Span, Track};
pub use song_parts::Part;

use crate::Result;

/// The name of the only section when none were found.
const WHOLE: &str = "Song";

#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    /// 0 when no beat was found.
    pub bpm: f32,
    pub beats_per_bar: u32,
    pub sections: Vec<Part>,
}

/// A decoded song at the rate of the audio, and its sections.
pub struct Import {
    pub sheet: Sheet,
    pub rate: u32,
    audio: Arc<[i16]>,
}

impl Import {
    /// Decodes the file at `path` and finds its sections. Takes seconds: not for the UI thread.
    pub fn open(path: &Path, rate: u32, beats_per_bar: u32) -> Result<Self> {
        let stereo = song_parts::decode(path, rate)?;
        let audio = to_i16(&stereo);
        let (bpm, sections) = song_parts::find(&stereo, rate, beats_per_bar).map_or_else(
            || {
                let end_s = (stereo.len() / 2) as f64 / rate as f64;
                (0.0, vec![Part { name: WHOLE.into(), group: 0, start_s: 0.0, end_s, bars: 0 }])
            },
            |found| (found.bpm, found.parts),
        );
        let mut sheet = Sheet { bpm, beats_per_bar, sections };
        sheet.join_until_it_fits();
        Ok(Self { sheet, rate, audio })
    }

    pub fn seconds(&self) -> f64 {
        (self.audio.len() / 2) as f64 / self.rate as f64
    }

    fn frame(&self, seconds: f64) -> usize {
        ((seconds.max(0.0) * self.rate as f64).round() as usize).min(self.audio.len() / 2)
    }

    fn span(&self, p: &Part) -> Span {
        let start = self.frame(p.start_s);
        Span { start, end: self.frame(p.end_s).max(start), bars: p.bars }
    }

    /// For `Guitar::backing`.
    pub fn track(&self) -> Box<Track> {
        let sections = self.sheet.sections.iter().map(|p| self.span(p)).collect();
        Box::new(Track { audio: self.audio.clone(), sections })
    }
}

fn to_i16(audio: &[f32]) -> Arc<[i16]> {
    audio.iter().map(|x| (x * 32_768.0).round() as i16).collect()
}
