//! Duplex audio: the input callback downmixes the microphone into a lock-free ring (and a copy into the
//! listening tap); the output callback takes it from there (`mic.rs`), runs `fx::Chain` and plays the result (and
//! a mono copy into the display tap), and the looper on top when there is one. The ring
//! holds only a few bursts, so the delay from microphone to loudspeaker stays at a few milliseconds plus what
//! the devices add.
//!
//! Shared module: near the same as trippy-synth `synth-core/src/audio.rs`; a change here belongs there too.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, Stream, StreamConfig};
use fx::Params;
use fx::looper::LoopState;

use super::devices;
use super::memory::Emulated;
use super::mic::{Breaks, MicBuffer};
use super::process::{MAX_FRAMES, Process};
use super::unwrap::Unwrap;
use crate::backing::BackingAudio;
use crate::latency::LatencyAudio;
use crate::looper::LoopAudio;
use crate::{Error, Result};

#[derive(Clone, Debug)]
pub struct AudioOptions {
    pub sample_rate: u32,
    /// Device callback size in frames; `None` lets the platform choose (AAudio: one burst).
    pub buffer_frames: Option<u32>,
    /// The preferred microphone, one of `mic_sources`, used when it is connected.
    pub mic_source: String,
    /// No devices: the microphone comes from the memory topic `audio::IN`, the output goes to `audio::OUT`.
    pub emulated: bool,
}

impl Default for AudioOptions {
    fn default() -> Self {
        Self { sample_rate: 48_000, buffer_frames: None, mic_source: devices::BUILTIN.into(), emulated: false }
    }
}

/// What the callbacks measure, for the UI.
#[derive(Default)]
pub struct Stats {
    /// Largest input callback, in frames.
    pub input_burst: AtomicUsize,
    /// Set once a stream can't go on: the device is gone or the stream must be rebuilt.
    pub failed: AtomicBool,
    /// Microphone samples at full scale or above, since the start: the input clips before the app.
    pub input_clipped: AtomicUsize,
    pub mic_breaks: Breaks,
}

/// A microphone sample this loud counts as clipped.
pub const CLIPPED: f32 = 0.99;

enum Backend {
    Device { _output: Stream, _input: Stream },
    Emulated(#[allow(dead_code)] Emulated),
}

pub struct Audio {
    _backend: Backend,
    pub sample_rate: u32,
    pub mic_name: String,
    pub mic_source: String,
    pub bluetooth: bool,
    /// What the sound comes out of, by name.
    pub output: String,
    pub stats: Arc<Stats>,
    /// What the looper shows.
    pub loop_state: Arc<LoopState>,
}

fn config(opts: &AudioOptions, channels: u16) -> StreamConfig {
    StreamConfig {
        channels,
        sample_rate: opts.sample_rate,
        buffer_size: opts.buffer_frames.map_or(BufferSize::Default, BufferSize::Fixed),
    }
}

fn on_error(stats: &Arc<Stats>, side: &'static str) -> impl FnMut(cpal::Error) + Send + 'static {
    let stats = stats.clone();
    move |e| {
        eprintln!("guitar_pal: {side} stream error: {e}");
        if matches!(e.kind(), cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceNotAvailable) {
            stats.failed.store(true, Ordering::Relaxed);
        }
    }
}

impl Audio {
    /// Opens microphone and output and starts the effect, with the looper between the clean stage and the effects
    /// and a finished song on top of everything. `listen` gets a copy of the microphone, for the listening
    /// thread, `display` a mono copy of the output; when one is full, samples are dropped there, never in the sound.
    pub fn start(
        opts: AudioOptions,
        params: Arc<Params>,
        mut listen: rtrb::Producer<f32>,
        display: rtrb::Producer<f32>,
        looper: LoopAudio,
        backing: BackingAudio,
        latency: LatencyAudio,
    ) -> Result<Self> {
        if opts.emulated {
            let stats = Arc::new(Stats::default());
            let process = Process::new(opts.sample_rate, params, display, looper, backing, latency);
            let loop_state = process.loop_state();
            let emulated = Emulated::start(process, listen, stats.clone());
            return Ok(Self {
                _backend: Backend::Emulated(emulated),
                sample_rate: opts.sample_rate,
                mic_name: "emulated".into(),
                mic_source: opts.mic_source,
                bluetooth: false,
                output: "emulated".into(),
                stats,
                loop_state,
            });
        }
        // cpal panics when opening a stream without the context.
        crate::platform::init_audio()?;
        let host = cpal::default_host();
        let out_dev = host.default_output_device().ok_or_else(|| Error::Audio("no output device".into()))?;
        let rate = devices::output_rate(&out_dev, opts.sample_rate);
        let opts = AudioOptions { sample_rate: rate, ..opts };
        let stats = Arc::new(Stats::default());

        let (in_dev, mic_source) =
            devices::input_device(&host, &opts.mic_source, rate).ok_or_else(|| Error::Audio("no microphone".into()))?;
        let in_ch = in_dev.default_input_config().map(|c| c.channels()).unwrap_or(1).clamp(1, 2) as usize;
        let (mut mic_tx, mic_rx) = rtrb::RingBuffer::<f32>::new(MAX_FRAMES * 4);
        let in_stats = stats.clone();
        let mut unwrap = [Unwrap::default(); 2];
        let input = in_dev
            .build_input_stream(
                config(&opts, in_ch as u16),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    in_stats.input_burst.fetch_max(data.len() / in_ch, Ordering::Relaxed);
                    let clipped = data.iter().filter(|s| s.abs() >= CLIPPED).count();
                    if clipped > 0 {
                        in_stats.input_clipped.fetch_add(clipped, Ordering::Relaxed);
                    }
                    for frame in data.chunks(in_ch) {
                        // Only the phone's microphone path overflows; elsewhere a large step is just a loud sound.
                        let fix = |(&s, u): (&f32, &mut Unwrap)| {
                            if cfg!(target_os = "android") { u.next(s, rate as f32) } else { s }
                        };
                        let sum: f32 = frame.iter().zip(&mut unwrap).map(fix).sum();
                        let mono = sum / in_ch as f32;
                        let _ = mic_tx.push(mono);
                        let _ = listen.push(mono);
                    }
                },
                on_error(&stats, "input"),
                None,
            )
            .map_err(|e| Error::Audio(format!("microphone: {e}")))?;
        input.play().map_err(|e| Error::Audio(format!("microphone: {e}")))?;
        let mic_name = in_dev.description().map_or_else(|_| "?".into(), |d| d.name().to_string());

        let out_ch = 2usize;
        let mut process = Process::new(rate, params, display, looper, backing, latency);
        let loop_state = process.loop_state();
        let mut mic = vec![0.0f32; MAX_FRAMES];
        let mut mic_buffer = MicBuffer::new(mic_rx, rate as f32);
        let out_stats = stats.clone();
        let output = out_dev
            .build_output_stream(
                config(&opts, out_ch as u16),
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let input_block = out_stats.input_burst.load(Ordering::Relaxed);
                    mic_buffer.begin(data.len() / out_ch, input_block, &out_stats.mic_breaks);
                    for chunk in data.chunks_mut(MAX_FRAMES * out_ch) {
                        let n = chunk.len() / out_ch;
                        mic_buffer.fill(&mut mic[..n]);
                        process.run(&mic[..n]);
                        for (i, frame) in chunk.chunks_mut(out_ch).enumerate() {
                            frame[0] = process.left[i];
                            frame[1] = process.right[i];
                        }
                    }
                },
                on_error(&stats, "output"),
                None,
            )
            .map_err(|e| Error::Audio(format!("output: {e}")))?;
        output.play().map_err(|e| Error::Audio(format!("output: {e}")))?;

        Ok(Self {
            _backend: Backend::Device { _output: output, _input: input },
            sample_rate: rate,
            mic_name,
            mic_source,
            bluetooth: devices::bluetooth_output(&host),
            output: devices::output_name(&host, &out_dev),
            stats,
            loop_state,
        })
    }
}
