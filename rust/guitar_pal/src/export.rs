//! Loops as WAV files for other programs. They are played by the same `fx::Looper` and `fx::Chain` as on stage,
//! only faster and without a microphone, so a file sounds like the app.
//!
//! ```text
//! part   dry, exactly its bars: put end to end it loops without a click, and a DAW adds its own effects
//! song   the whole arrangement once, with echo and reverb, until they have died away
//! ```

use std::path::Path;
use std::sync::Arc;

use fx::looper::{LoopCommand, LoopEvent, Looper, SONG_PARTS, Sink, Switch};
use fx::params::KNOBS;
use fx::{Chain, Params};
use hound::{SampleFormat, WavSpec, WavWriter};

use crate::song::wav;
use crate::{Error, Result};

const BLOCK: usize = 512;
const BITS: u16 = 24;
/// Silence through the effects first: their gains glide up from 0.
const SETTLE_S: f32 = 0.5;
/// The echo and the reverb get this long at most.
const TAIL_S: f32 = 10.0;
/// They have died away below this: -60 dB.
const QUIET: f32 = 0.001;

/// What to write.
#[derive(Clone, Debug, PartialEq)]
pub enum Export {
    /// The part in this slot.
    Part(usize),
    /// Parts one after another: (slot, times).
    Song(Vec<(usize, u32)>),
}

impl Export {
    /// The slots it needs, each once.
    pub(crate) fn slots(&self) -> Vec<usize> {
        let mut slots = match self {
            Export::Part(slot) => vec![*slot],
            Export::Song(parts) => parts.iter().map(|p| p.0).collect(),
        };
        slots.sort_unstable();
        slots.dedup();
        slots
    }
}

/// A loop copied out of the running looper: stereo, with the seam after its end.
pub(crate) struct LoopCopy {
    pub slot: usize,
    pub audio: Box<[f32]>,
    pub bars: u32,
    pub gain: f32,
}

/// The loops and the grid they were played on.
pub(crate) struct Recording {
    pub rate: u32,
    pub bpm: f32,
    pub beats_per_bar: u32,
    pub loops: Vec<LoopCopy>,
}

impl Recording {
    pub fn write(self, what: &Export, params: &Params, path: &Path) -> Result<()> {
        match what {
            Export::Part(slot) => self.write_part(*slot, path),
            Export::Song(parts) => self.write_song(parts, params, path),
        }
    }

    fn write_part(self, slot: usize, path: &Path) -> Result<()> {
        let (rate, frames) = (self.rate, self.frames(slot)?);
        let mut looper = self.into_looper();
        looper.command(LoopCommand::Play { slot, switch: Switch::NextBar }, &mut Nowhere);
        // The second pass: its start already holds the crossfade out of the end.
        play(&mut looper, frames, |_, _| Ok(()))?;
        let mut audio = Vec::with_capacity(2 * frames);
        play(&mut looper, frames, |l, r| {
            audio.extend(l.iter().zip(r.iter()).flat_map(|(&l, &r)| [l, r]));
            Ok(())
        })?;
        let peak = audio.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        let scale = if peak > 1.0 { 1.0 / peak } else { 1.0 };
        let mut file = Wav::create(path, rate)?;
        file.write(audio.iter().map(|s| s * scale))?;
        file.finish()
    }

    fn write_song(self, parts: &[(usize, u32)], params: &Params, path: &Path) -> Result<()> {
        let len = parts.len();
        if len == 0 {
            return Err(Error::Song("nothing recorded yet".into()));
        }
        let mut song = [(0, 0); SONG_PARTS];
        let all = song.get_mut(..len).ok_or_else(|| Error::Song(format!("a song holds {SONG_PARTS} parts")))?;
        all.copy_from_slice(parts);
        let mut frames = 0;
        for &(slot, times) in parts {
            frames += self.frames(slot)? * times.max(1) as usize;
        }
        let rate = self.rate as f32;
        let mut chain = Chain::new(rate, Arc::new(as_heard(params)));
        let settle = &mut [0.0; BLOCK];
        for _ in 0..(SETTLE_S * rate) as usize / BLOCK {
            chain.back(settle, &mut [0.0; BLOCK]);
        }

        let mut file = Wav::create(path, self.rate)?;
        let mut looper = self.into_looper();
        looper.command(LoopCommand::Song { parts: song, len, again: 0 }, &mut Nowhere);
        let mut late = chain.delay();
        play(&mut looper, frames, |l, r| {
            chain.back(l, r);
            let skip = late.min(l.len());
            late -= skip;
            file.write_channels(&l[skip..], &r[skip..])
        })?;
        looper.command(LoopCommand::Stop, &mut Nowhere);
        let mut tail = Vec::new();
        play(&mut looper, (TAIL_S * rate) as usize, |l, r| {
            chain.back(l, r);
            tail.extend(l.iter().zip(r.iter()).flat_map(|(&l, &r)| [l, r]));
            Ok(())
        })?;
        let audible = tail.iter().rposition(|s| s.abs() > QUIET).map_or(0, |last| (last / 2 + 1) * 2);
        file.write(tail[..audible].iter().copied())?;
        file.finish()
    }

    fn bar_frames(&self) -> usize {
        fx::clock::BarClock::new(self.rate as f32, self.bpm, self.beats_per_bar).samples_per_bar() as usize
    }

    fn frames(&self, slot: usize) -> Result<usize> {
        let part = self.loops.iter().find(|l| l.slot == slot);
        let part = part.ok_or_else(|| Error::Song(format!("slot {} is empty", slot + 1)))?;
        Ok(part.bars as usize * self.bar_frames())
    }

    fn into_looper(self) -> Looper {
        let mut looper = Looper::new(self.rate as f32);
        looper.set_monitor(false);
        looper.command(LoopCommand::Tempo { bpm: self.bpm, beats_per_bar: self.beats_per_bar }, &mut Nowhere);
        for LoopCopy { slot, audio, bars, gain } in self.loops {
            looper.command(LoopCommand::Load { slot, audio, bars }, &mut Nowhere);
            looper.command(LoopCommand::Volume { slot, gain }, &mut Nowhere);
        }
        looper
    }
}

/// The knobs as they are set, but at full level: how loud the speaker is turned is no part of the song.
fn as_heard(params: &Params) -> Params {
    let copy = Params::default();
    for (name, ..) in KNOBS {
        copy.set(name, params.get(name).unwrap_or_default());
    }
    copy.output_gain_db.set(0.0);
    copy
}

/// Runs the looper for `frames`, block by block, and hands each block to `out`.
fn play(looper: &mut Looper, frames: usize, mut out: impl FnMut(&mut [f32], &mut [f32]) -> Result<()>) -> Result<()> {
    let (mut left, mut right, mut clicks) = ([0.0; BLOCK], [0.0; BLOCK], [0.0; BLOCK]);
    let mut todo = frames;
    while todo > 0 {
        let n = todo.min(BLOCK);
        let (l, r) = (&mut left[..n], &mut right[..n]);
        l.fill(0.0);
        r.fill(0.0);
        looper.process(l, r, &mut clicks[..n], &mut Nowhere);
        out(l, r)?;
        todo -= n;
    }
    Ok(())
}

/// Nobody listens to this looper's reports, and off the audio thread its buffers may simply go.
struct Nowhere;

impl Sink for Nowhere {
    fn event(&mut self, _: LoopEvent) {}
    fn free(&mut self, _: Box<[f32]>) {}
}

struct Wav(WavWriter<std::io::BufWriter<std::fs::File>>);

impl Wav {
    fn create(path: &Path, sample_rate: u32) -> Result<Self> {
        let spec = WavSpec { channels: 2, sample_rate, bits_per_sample: BITS, sample_format: SampleFormat::Int };
        WavWriter::create(path, spec).map(Self).map_err(wav)
    }

    fn write(&mut self, samples: impl IntoIterator<Item = f32>) -> Result<()> {
        let full = ((1 << (BITS - 1)) - 1) as f32;
        samples.into_iter().try_for_each(|s| self.0.write_sample((s.clamp(-1.0, 1.0) * full) as i32)).map_err(wav)
    }

    fn write_channels(&mut self, left: &[f32], right: &[f32]) -> Result<()> {
        self.write(left.iter().zip(right).flat_map(|(&l, &r)| [l, r]))
    }

    fn finish(self) -> Result<()> {
        self.0.finalize().map_err(wav)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::read_wav;

    const RATE: u32 = 8_000;
    /// One bar of 4/4 at 120 BPM.
    const BAR: usize = 2 * RATE as usize;
    const SEAM: usize = RATE as usize / 200;

    /// `bars` bars at the constant `level`, seam included.
    fn flat(slot: usize, bars: u32, level: f32, gain: f32) -> LoopCopy {
        LoopCopy { slot, audio: vec![level; 2 * (bars as usize * BAR + SEAM)].into(), bars, gain }
    }

    fn recording(loops: Vec<LoopCopy>) -> Recording {
        Recording { rate: RATE, bpm: 120.0, beats_per_bar: 4, loops }
    }

    fn written(name: &str, r: Recording, what: Export, params: &Params) -> Vec<f32> {
        let path = std::env::temp_dir().join(format!("guitar_pal_export_{}_{name}.wav", std::process::id()));
        r.write(&what, params, &path).unwrap();
        let (rate, audio) = read_wav(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(rate, RATE);
        audio
    }

    fn dry() -> Params {
        let p = Params::default();
        p.set("reverb_mix", 0.0);
        p.set("echo_mix", 0.0);
        p
    }

    #[test]
    fn a_part_is_exactly_its_bars_and_loops_without_a_step() {
        // A ramp that would jump at its end; the seam goes on where the loop ended.
        let frames = 2 * BAR;
        let ramp = |i: usize| 0.5 * i as f32 / frames as f32;
        let audio = (0..frames + SEAM).flat_map(|i| [ramp(i), -ramp(i)]).collect();
        let part = LoopCopy { slot: 3, audio, bars: 2, gain: 1.0 };
        let v = written("part", recording(vec![part]), Export::Part(3), &Params::default());
        assert_eq!(v.len(), 2 * frames);
        let (first, last) = (v[0], v[v.len() - 2]);
        assert!((first - last).abs() < 0.02, "{last} goes on with {first}");
        assert!((v[2 * BAR] - ramp(BAR)).abs() < 1e-4, "dry and in place: {}", v[2 * BAR]);
        assert!((v[2 * BAR + 1] + ramp(BAR)).abs() < 1e-4, "in stereo");
    }

    #[test]
    fn a_part_keeps_its_volume_but_never_clips() {
        let quiet = written("quiet", recording(vec![flat(0, 1, 0.5, 0.4)]), Export::Part(0), &dry());
        assert!((quiet[BAR] - 0.2).abs() < 1e-3, "{}", quiet[BAR]);
        let loud = written("loud", recording(vec![flat(0, 1, 0.9, 2.0)]), Export::Part(0), &dry());
        assert!((loud[BAR] - 1.0).abs() < 1e-3, "{}", loud[BAR]);
    }

    #[test]
    fn a_song_has_its_parts_in_order_and_ends_with_the_last() {
        let loops = vec![flat(1, 1, 0.2, 1.0), flat(4, 2, 0.4, 1.0)];
        let params = dry();
        params.set("output_gain_db", -40.0);
        let v = written("song", recording(loops), Export::Song(vec![(1, 2), (4, 1), (1, 1)]), &params);
        let bar = |i: usize| v[2 * (i * BAR + 9 * BAR / 10)];
        let got: Vec<f32> = (0..5).map(|i| (bar(i) * 100.0).round() / 100.0).collect();
        assert_eq!(got, [0.2, 0.2, 0.4, 0.4, 0.2], "whatever the speaker is turned to");
        let after = v.len() / 2 - 5 * BAR;
        assert!(after <= SEAM, "{after} frames after the end");
    }

    #[test]
    fn the_reverb_of_a_song_rings_out() {
        let params = Params::default();
        params.set("reverb_mix", 0.6);
        params.set("decay_s", 2.0);
        let mut noise = 1u32;
        let audio = (0..2 * (BAR + SEAM)).map(|_| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            0.5 * (noise as f32 / u32::MAX as f32 - 0.5)
        });
        let part = LoopCopy { slot: 0, audio: audio.collect(), bars: 1, gain: 1.0 };
        let v = written("tail", recording(vec![part]), Export::Song(vec![(0, 1)]), &params);
        let tail_s = (v.len() / 2 - BAR) as f32 / RATE as f32;
        assert!((0.5..5.0).contains(&tail_s), "{tail_s} s");
        assert!(v[v.len() - 200..].iter().all(|s| s.abs() < 0.01), "ends quietly");
    }

    #[test]
    fn an_empty_part_is_an_error() {
        let path = std::env::temp_dir().join("guitar_pal_export_never.wav");
        assert!(recording(vec![]).write(&Export::Part(0), &dry(), &path).is_err());
        assert!(recording(vec![]).write(&Export::Song(vec![]), &dry(), &path).is_err());
        let many = Export::Song(vec![(0, 1); SONG_PARTS + 1]);
        assert!(recording(vec![flat(0, 1, 0.5, 1.0)]).write(&many, &dry(), &path).is_err(), "none is left out");
        assert!(!path.exists());
    }
}
