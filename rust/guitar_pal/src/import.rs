//! A finished song to play along with, from a WAV or MP3 file: decoded, with its sections found
//! (`fx::structure`), kept whole, or turned into parts for the looper.
//!
//! ```text
//!   imports/My Song/song.mp3        the file as it was
//!   imports/My Song/sections.json   tempo, meter, and the sections as the player named them
//! ```

mod decode;
mod parts;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use fx::backing::{Span, Track};
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::song::{err, folder, io};

const FILE: &str = "sections.json";
/// The name of the only section when none were found.
const WHOLE: &str = "Song";

/// A section as it is shown and may be renamed; sections of one name are the same part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    /// Sections that sound the same have the same number.
    pub group: usize,
    pub start_s: f64,
    pub end_s: f64,
    /// 0 when no bars were found.
    pub bars: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    /// 0 when no beat was found.
    pub bpm: f32,
    pub beats_per_bar: u32,
    /// The song's file, beside this one.
    pub file: String,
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
        let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let file = if extension.is_empty() { "song".into() } else { format!("song.{extension}") };
        Ok(Self { sheet: Sheet { bpm, beats_per_bar, file, sections }, rate, audio })
    }

    /// The song kept as `name` in `dir`, with the sections as they were saved.
    pub fn reopen(dir: &Path, name: &str, rate: u32) -> Result<Self> {
        let at = folder(dir, name)?;
        let text = fs::read_to_string(at.join(FILE)).map_err(io)?;
        let mut sheet: Sheet = serde_json::from_str(&text).map_err(|e| err(format!("{name}: {e}")))?;
        // The file is a plain name: a sheet must not lead out of its folder.
        let file = Path::new(&sheet.file).file_name().ok_or_else(|| err(format!("{name}: no song file")))?;
        let file = file.to_string_lossy().into_owned();
        let audio = to_i16(&decode::decode(&at.join(&file), rate)?);
        sheet.file = file;
        Ok(Self { sheet, rate, audio })
    }

    /// Keeps the song whole as `name` in `dir`: a copy of `original` and the sections.
    pub fn keep(&self, original: &Path, dir: &Path, name: &str) -> Result<()> {
        let at = folder(dir, name)?;
        fs::create_dir_all(&at).map_err(io)?;
        let file = at.join(&self.sheet.file);
        // Copying a file onto itself would empty it.
        let same = matches!((original.canonicalize(), file.canonicalize()), (Ok(a), Ok(b)) if a == b);
        if !same {
            fs::copy(original, file).map_err(io)?;
        }
        let text = serde_json::to_string_pretty(&self.sheet).map_err(|e| err(e.to_string()))?;
        // Last: only a folder with this file counts as a song.
        fs::write(at.join(FILE), text).map_err(io)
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

/// The songs kept in `dir`, sorted by name.
pub fn list(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let kept = entries.flatten().filter(|e| e.path().join(FILE).is_file());
    let mut names: Vec<String> = kept.filter_map(|e| e.file_name().into_string().ok()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

fn to_i16(audio: &[f32]) -> Arc<[i16]> {
    audio.iter().map(|x| (x * 32_768.0).round() as i16).collect()
}
