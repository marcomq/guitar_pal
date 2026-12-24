//! Songs on disk: a folder per song with `song.json` and one WAV file per loop, readable without the app.
//!
//! ```text
//!   songs/My Song/song.json     tempo, meter, sample rate, the slot names, which slot holds which file
//!   songs/My Song/2 Verse.wav   32-bit float stereo: the loop and the few ms of its seam
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use hound::{SampleFormat, WavSpec, WavWriter};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

const FILE: &str = "song.json";
/// A song being written; it replaces the old one only once complete.
const PART: &str = ".saving";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Song {
    pub bpm: f32,
    pub beats_per_bar: u32,
    /// Of the WAV files; on a device with another rate they are resampled when loaded.
    pub rate: u32,
    pub names: Vec<String>,
    pub loops: Vec<SavedLoop>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLoop {
    pub slot: usize,
    pub bars: u32,
    pub file: String,
    /// The part's volume, 1 as recorded; songs saved before 2026-12-21 have none.
    #[serde(default = "as_recorded")]
    pub gain: f32,
}

pub(crate) fn as_recorded() -> f32 {
    1.0
}

/// The songs saved in `dir`, sorted by name.
pub fn list(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().join(FILE).is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.ends_with(PART))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The folder of the song `name` in `dir`; refused for a name that is no plain folder name.
pub fn folder(dir: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    let plain = !name.is_empty() && !name.starts_with('.') && !name.ends_with(PART) && !name.contains(['/', '\\', ':']);
    if plain { Ok(dir.join(name)) } else { Err(err(format!("{name:?} can't be a song name"))) }
}

/// Deletes the song `name` from `dir`, with its loops. The name is taken as `list` gives it, spaces around it too.
pub fn delete(dir: &Path, name: &str) -> Result<()> {
    folder(dir, name)?;
    let folder = dir.join(name);
    if !folder.join(FILE).is_file() {
        return Err(err(format!("there is no song {name:?}")));
    }
    fs::remove_dir_all(folder).map_err(io)
}

/// A file name for the loop in `slot` called `name`: "2 Verse.wav".
pub fn file_name(slot: usize, name: &str) -> String {
    let name: String = name.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect();
    format!("{} {}.wav", slot + 1, name.trim())
}

pub fn read(folder: &Path) -> Result<Song> {
    let text = fs::read_to_string(folder.join(FILE)).map_err(|e| err(format!("{}: {e}", folder.display())))?;
    serde_json::from_str(&text).map_err(|e| err(format!("{}: {e}", folder.display())))
}

/// Writes `song` with its loops, `audio[i]` the stereo of `song.loops[i]`, replacing the song in `folder`.
pub fn write(folder: &Path, song: &Song, audio: &[&[f32]]) -> Result<()> {
    let part = PathBuf::from(format!("{}{PART}", folder.display()));
    let _ = fs::remove_dir_all(&part);
    fs::create_dir_all(&part).map_err(io)?;
    for (l, pcm) in song.loops.iter().zip(audio) {
        write_wav(&part.join(&l.file), song.rate, pcm)?;
    }
    fs::write(part.join(FILE), serde_json::to_string_pretty(song).map_err(|e| err(e.to_string()))?).map_err(io)?;
    if folder.exists() {
        fs::remove_dir_all(folder).map_err(io)?;
    }
    fs::rename(&part, folder).map_err(io)
}

pub fn write_wav(path: &Path, rate: u32, stereo: &[f32]) -> Result<()> {
    let spec = WavSpec { channels: 2, sample_rate: rate, bits_per_sample: 32, sample_format: SampleFormat::Float };
    let mut w = WavWriter::create(path, spec).map_err(wav)?;
    for &s in stereo {
        w.write_sample(s).map_err(wav)?;
    }
    w.finalize().map_err(wav)
}

/// The sample rate and the interleaved stereo of a WAV file; mono comes back on both channels.
pub fn read_wav(path: &Path) -> Result<(u32, Vec<f32>)> {
    Ok(song_parts::read_wav(path)?)
}

/// Interleaved stereo from one sample rate to another, by linear interpolation.
pub fn resample(stereo: &[f32], from: u32, to: u32) -> Vec<f32> {
    let frames = stereo.len() / 2;
    let out = (frames as u64 * to as u64 / from.max(1) as u64) as usize;
    let step = from as f64 / to.max(1) as f64;
    let at = |f: usize, ch: usize| stereo.get(2 * f.min(frames.saturating_sub(1)) + ch).copied().unwrap_or(0.0);
    let mut v = Vec::with_capacity(2 * out);
    for i in 0..out {
        let x = i as f64 * step;
        let (f, t) = (x as usize, (x.fract()) as f32);
        for ch in 0..2 {
            v.push(at(f, ch) * (1.0 - t) + at(f + 1, ch) * t);
        }
    }
    v
}

pub(crate) fn err(message: impl Into<String>) -> Error {
    Error::Song(message.into())
}

pub(crate) fn io(e: std::io::Error) -> Error {
    err(e.to_string())
}

pub(crate) fn wav(e: hound::Error) -> Error {
    err(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_folder_names() {
        let dir = Path::new("/songs");
        assert_eq!(folder(dir, " My Song ").unwrap(), dir.join("My Song"));
        for bad in ["", "  ", "../up", "a/b", ".hidden", "x.saving"] {
            assert!(folder(dir, bad).is_err(), "{bad:?}");
        }
        assert_eq!(file_name(1, "Verse 2/ok?"), "2 Verse 2ok.wav");
    }

    #[test]
    fn resampling_keeps_the_length_in_time() {
        let stereo: Vec<f32> = (0..2 * 441).map(|i| (i / 2) as f32).collect();
        let out = resample(&stereo, 44_100, 48_000);
        assert_eq!(out.len(), 2 * 480);
        assert_eq!((out[0], out[1]), (0.0, 0.0));
        assert!((out[2 * 240] - 220.5).abs() < 0.01, "{}", out[2 * 240]);
        assert_eq!(resample(&stereo, 48_000, 48_000), stereo);
    }

    #[test]
    fn a_song_from_before_volumes_plays_as_recorded() {
        let old: SavedLoop = serde_json::from_str(r#"{"slot":1,"bars":2,"file":"2 Verse.wav"}"#).unwrap();
        assert_eq!(old.gain, 1.0);
    }

    #[test]
    fn only_the_song_itself_is_deleted() {
        let dir = std::env::temp_dir().join(format!("guitar_pal_delete_{}", std::process::id()));
        for name in ["Old", "Mine"] {
            fs::create_dir_all(dir.join(name)).unwrap();
            fs::write(dir.join(name).join(FILE), "{}").unwrap();
        }
        fs::create_dir_all(dir.join("No song")).unwrap();
        // Not saved by the app, but listed: the spaces are part of the name.
        fs::create_dir_all(dir.join(" Mine ")).unwrap();
        fs::write(dir.join(" Mine ").join(FILE), "{}").unwrap();
        assert_eq!(list(&dir), [" Mine ", "Mine", "Old"]);
        delete(&dir, " Mine ").unwrap();
        assert_eq!(list(&dir), ["Mine", "Old"]);
        delete(&dir, "Old").unwrap();
        assert_eq!(list(&dir), ["Mine"]);
        for bad in ["Old", "No song", "", "../Mine"] {
            assert!(delete(&dir, bad).is_err(), "{bad:?}");
        }
        assert!(dir.join("No song").is_dir());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_song_is_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("guitar_pal_songs_{}", std::process::id()));
        let song = Song {
            bpm: 97.5,
            beats_per_bar: 3,
            rate: 8_000,
            names: crate::looper::DEFAULT_NAMES.map(String::from).to_vec(),
            loops: vec![SavedLoop { slot: 1, bars: 2, file: file_name(1, "Verse"), gain: 0.5 }],
        };
        let pcm: Vec<f32> = (0..200).map(|i| i as f32 / 200.0).collect();
        let at = folder(&dir, "Test").unwrap();
        write(&at, &song, &[&pcm]).unwrap();
        write(&at, &song, &[&pcm]).unwrap();
        assert_eq!(list(&dir), ["Test"]);
        assert_eq!(read(&at).unwrap(), song);
        assert_eq!(read_wav(&at.join("2 Verse.wav")).unwrap(), (8_000, pcm));
        fs::remove_dir_all(&dir).unwrap();
    }
}
