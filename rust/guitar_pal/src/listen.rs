//! The listening thread: reads the dry microphone tap, brings it to 16 kHz and puts it on `[audio.mic]` in
//! chunks of 64 ms (`music::pcm_message`), where the `music` route listens to it. When the topic is full, a chunk
//! is dropped: nothing here waits for the routes. The same 16 kHz go into the voice thread's ring, dropped
//! there too when it is full.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use mq_bridge::get_or_create_channel;
use mq_bridge::models::MemoryConfig;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use crate::control::{AUDIO, CAPACITY};
use crate::music::pcm_message;
use crate::{Error, Result};

const TARGET_RATE: u32 = fx::listen::RATE as u32;
const CHUNK: usize = 1024;
const READ: usize = 1024;
const IDLE: Duration = Duration::from_millis(5);

pub(crate) struct Listen {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Listen {
    pub fn start(sample_rate: u32, tap: rtrb::Consumer<f32>, speech: rtrb::Producer<f32>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("guitar-listen".into())
            .spawn(move || {
                if let Err(e) = run(sample_rate, tap, speech, &stopped) {
                    eprintln!("guitar_pal: listen: {e}");
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Listen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(
    sample_rate: u32,
    mut tap: rtrb::Consumer<f32>,
    mut speech: rtrb::Producer<f32>,
    stop: &AtomicBool,
) -> Result<()> {
    let channel = get_or_create_channel(&MemoryConfig::new(AUDIO, Some(CAPACITY)));
    let mut resampler = Resampler16k::new(sample_rate)?;
    let mut buf = [0.0f32; READ];
    let mut out = Vec::with_capacity(4 * CHUNK);
    while !stop.load(Ordering::Relaxed) {
        let n = tap.slots().min(READ);
        if n == 0 {
            std::thread::sleep(IDLE);
            continue;
        }
        for s in &mut buf[..n] {
            *s = tap.pop().unwrap_or(0.0);
        }
        let new = out.len();
        resampler.push(&buf[..n], &mut out)?;
        for &s in &out[new..] {
            if speech.push(s).is_err() {
                break;
            }
        }
        while out.len() >= CHUNK {
            let _ = channel.sender.try_send(vec![pcm_message(&out[..CHUNK])]);
            out.drain(..CHUNK);
        }
    }
    Ok(())
}

/// Streaming conversion of mono audio at any rate to 16 kHz; the resampler's delay is dropped. From llm_pal's
/// `pal/src/hear/resample.rs`, by the same author.
struct Resampler16k {
    fft: Option<Fft<f32>>,
    pending: Vec<f32>,
    out_buf: Vec<f32>,
    skip: usize,
}

impl Resampler16k {
    fn new(input_rate: u32) -> Result<Self> {
        let fft = if input_rate == TARGET_RATE {
            None
        } else {
            let fft = Fft::new(input_rate as usize, TARGET_RATE as usize, CHUNK, 1, FixedSync::Input)
                .map_err(resample_error)?;
            Some(fft)
        };
        let out_len = fft.as_ref().map_or(0, |f| f.output_frames_max());
        let skip = fft.as_ref().map_or(0, |f| f.output_delay());
        Ok(Self { fft, pending: Vec::with_capacity(CHUNK), out_buf: vec![0.0; out_len], skip })
    }

    fn push(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        let Some(fft) = &mut self.fft else {
            out.extend_from_slice(input);
            return Ok(());
        };
        let mut rest = input;
        while !rest.is_empty() {
            let take = (CHUNK - self.pending.len()).min(rest.len());
            self.pending.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.pending.len() < CHUNK {
                break;
            }
            let input = InterleavedSlice::new(&self.pending[..], 1, CHUNK).map_err(resample_error)?;
            let cap = self.out_buf.len();
            let mut output = InterleavedSlice::new_mut(&mut self.out_buf[..], 1, cap).map_err(resample_error)?;
            let (_, written) = fft.process_into_buffer(&input, &mut output, None).map_err(resample_error)?;
            self.pending.clear();
            let drop = self.skip.min(written);
            self.skip -= drop;
            out.extend_from_slice(&self.out_buf[drop..written]);
        }
        Ok(())
    }
}

fn resample_error(e: impl std::fmt::Display) -> Error {
    Error::Audio(format!("resampler: {e}"))
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    #[test]
    fn downsamples_48k_keeping_pitch_and_length() {
        let input: Vec<f32> = (0..96_000).map(|i| (TAU * 440.0 * i as f32 / 48_000.0).sin() * 0.5).collect();
        let mut r = Resampler16k::new(48_000).unwrap();
        let mut out = Vec::new();
        for piece in input.chunks(333) {
            r.push(piece, &mut out).unwrap();
        }
        assert!((out.len() as i64 - 32_000).abs() < 2 * CHUNK as i64, "{}", out.len());
        let core = &out[out.len() / 10..out.len() * 9 / 10];
        let ups = core.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        let freq = ups as f32 * TARGET_RATE as f32 / core.len() as f32;
        assert!((freq - 440.0).abs() < 4.4, "{freq}");
    }
}
