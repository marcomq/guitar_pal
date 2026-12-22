//! A finished song from a WAV or MP3 file: decoded, with its sections found (`fx::structure`), and turned into
//! loops for the looper: the whole song as one, or every different section.

mod decode;
mod parts;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;

use fx::backing::{Span, Track};

use crate::Result;

/// The name of the only section when none were found.
const WHOLE: &str = "Song";

/// A section as it is shown and may be renamed; sections of one name are the same part.
#[derive(Debug, Clone, PartialEq)]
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
        let stereo = decode::decode(path, rate)?;
        let mono: Vec<f32> = stereo.as_chunks::<2>().0.iter().map(|[l, r]| 0.5 * (l + r)).collect();
        let audio = to_i16(&stereo);
        drop(stereo);
        let seconds = |frame: usize| frame as f64 / rate as f64;
        let found = fx::structure::structure(&mono, rate as f32, beats_per_bar);
        let (bpm, sections) = match found {
            Some(s) => {
                let part = |s: fx::structure::Section| Part {
                    name: s.name,
                    group: s.group,
                    start_s: seconds(s.start),
                    end_s: seconds(s.end),
                    bars: s.bars,
                };
                (s.bpm, s.sections.into_iter().map(part).collect())
            }
            None => {
                let whole = Part { name: WHOLE.into(), group: 0, start_s: 0.0, end_s: seconds(mono.len()), bars: 0 };
                (0.0, vec![whole])
            }
        };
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
