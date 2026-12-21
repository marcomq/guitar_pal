//! A song file as stereo at the rate of the audio.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use hound::WavReader;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as Mp3Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::Result;
use crate::song::{err, io, read_wav, wav};

/// Longer is refused: the decoded song stays in memory, 11 MB a minute.
const MAX_MINUTES: usize = 12;
const CHUNK: usize = 1024;

/// Interleaved stereo of the WAV or MP3 file at `path`.
pub(super) fn decode(path: &Path, rate: u32) -> Result<Vec<f32>> {
    let mut head = [0; 4];
    File::open(path).and_then(|mut f| f.read_exact(&mut head)).map_err(io)?;
    let (from, stereo) = if &head == b"RIFF" { read_short_wav(path)? } else { read_mp3(path)? };
    if from == 0 || stereo.is_empty() {
        return Err(err("there is no sound in this file"));
    }
    if from == rate { Ok(stereo) } else { resample(&stereo, from, rate) }
}

/// Checks the length first: reading an hour would take gigabytes.
fn read_short_wav(path: &Path) -> Result<(u32, Vec<f32>)> {
    let header = WavReader::open(path).map_err(wav)?;
    if header.duration() as usize > MAX_MINUTES * 60 * header.spec().sample_rate as usize {
        return Err(too_long());
    }
    read_wav(path)
}

fn read_mp3(path: &Path) -> Result<(u32, Vec<f32>)> {
    let not_mp3 = |_: Mp3Error| err("only WAV and MP3 files can be opened");
    let stream = MediaSourceStream::new(Box::new(File::open(path).map_err(io)?), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp3");
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
        .map_err(not_mp3)?;
    let track = format.default_track(TrackType::Audio).ok_or_else(|| err("there is no sound in this file"))?;
    let (id, params) = (track.id, track.codec_params.as_ref().and_then(|p| p.audio()));
    let params = params.ok_or_else(|| err("there is no sound in this file"))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(not_mp3)?;

    let (mut rate, mut stereo, mut block) = (0, Vec::new(), Vec::<f32>::new());
    // A broken end keeps what was read before; a broken packet is left out, as players do.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(Mp3Error::DecodeError(_) | Mp3Error::IoError(_)) => continue,
            Err(e) => return Err(err(format!("the MP3 file can't be read: {e}"))),
        };
        let channels = decoded.spec().channels().count().max(1);
        rate = decoded.spec().rate();
        decoded.copy_to_vec_interleaved(&mut block);
        stereo.extend(block.chunks_exact(channels).flat_map(|f| [f[0], f[channels.min(2) - 1]]));
        if stereo.len() / 2 > MAX_MINUTES * 60 * rate as usize {
            return Err(too_long());
        }
    }
    Ok((rate, stereo))
}

fn too_long() -> crate::Error {
    err(format!("the song is longer than {MAX_MINUTES} minutes"))
}

fn resample(stereo: &[f32], from: u32, to: u32) -> Result<Vec<f32>> {
    let failed = |e: &dyn std::fmt::Display| err(format!("resampler: {e}"));
    let frames = stereo.len() / 2;
    let mut fft = Fft::new(from as usize, to as usize, CHUNK, 2, FixedSync::Both).map_err(|e| failed(&e))?;
    let input = InterleavedSlice::new(stereo, 2, frames).map_err(|e| failed(&e))?;
    Ok(fft.process_all(&input, frames, None).map_err(|e| failed(&e))?.take_data())
}
