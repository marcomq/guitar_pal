//! Duplex audio: the input callback downmixes the microphone into a lock-free ring (and a copy into the
//! analysis tap); the output callback takes it from there, runs `fx::Chain` and plays the result (and a mono
//! copy into the display tap), and the looper on top when there is one. The ring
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

use super::devices::{self, MicSource};
use super::memory::Emulated;
use super::process::{MAX_FRAMES, Process};
use crate::backing::BackingAudio;
use crate::looper::LoopAudio;
use crate::{Error, Result};

#[derive(Clone, Copy, Debug)]
pub struct AudioOptions {
    pub sample_rate: u32,
    /// Device callback size in frames; `None` lets the platform choose (AAudio: one burst).
    pub buffer_frames: Option<u32>,
    /// Android: the preferred microphone, used when it is connected.
    pub mic_source: MicSource,
    /// No devices: the microphone comes from the memory topic `audio::IN`, the output goes to `audio::OUT`.
    pub emulated: bool,
}

impl Default for AudioOptions {
    fn default() -> Self {
        Self { sample_rate: 48_000, buffer_frames: None, mic_source: MicSource::Headset, emulated: false }
    }
}

/// What the callbacks measure, for the UI.
#[derive(Default)]
pub struct Stats {
    /// Largest output and input callback, in frames.
    pub output_burst: AtomicUsize,
    pub input_burst: AtomicUsize,
    /// Microphone frames waiting in the ring at the last output callback.
    pub backlog: AtomicUsize,
    /// Set once a stream can't go on: the device is gone or the stream must be rebuilt.
    pub failed: AtomicBool,
    /// Microphone samples at full scale or above, since the start: the input clips before the app.
    pub input_clipped: AtomicUsize,
}

/// A microphone sample this loud counts as clipped.
pub const CLIPPED: f32 = 0.99;

impl Stats {
    /// The delay this side adds, in ms: what waits in the ring plus one output burst. The devices' own
    /// buffers come on top.
    pub fn buffer_ms(&self, sample_rate: u32) -> f32 {
        let frames = self.backlog.load(Ordering::Relaxed) + self.output_burst.load(Ordering::Relaxed);
        frames as f32 * 1000.0 / sample_rate as f32
    }
}

enum Backend {
    Device { _output: Stream, _input: Stream },
    Emulated(#[allow(dead_code)] Emulated),
}

pub struct Audio {
    _backend: Backend,
    pub sample_rate: u32,
    pub mic_name: String,
    pub mic_source: MicSource,
    pub bluetooth: bool,
    pub stats: Arc<Stats>,
    /// What the looper shows, when it was started with one.
    pub loop_state: Option<Arc<LoopState>>,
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
    /// Opens microphone and output and starts the effect. `tap` and `listen` get a copy of the microphone, for
    /// the guard and the listening beside the audio thread, `display` a mono copy of the output; when one is
    /// full, samples are dropped there, never in the sound.
    pub fn start(
        opts: AudioOptions,
        params: Arc<Params>,
        tap: rtrb::Producer<f32>,
        listen: rtrb::Producer<f32>,
        display: rtrb::Producer<f32>,
    ) -> Result<Self> {
        Self::start_with_looper(opts, params, tap, listen, display, None)
    }

    /// As `start`, with a looper between the clean stage and the effects: it records the clean signal, the effects
    /// then apply to the live signal and the loops alike.
    pub fn start_with_looper(
        opts: AudioOptions,
        params: Arc<Params>,
        tap: rtrb::Producer<f32>,
        listen: rtrb::Producer<f32>,
        display: rtrb::Producer<f32>,
        looper: Option<LoopAudio>,
    ) -> Result<Self> {
        Self::start_with_backing(opts, params, tap, listen, display, looper, None)
    }

    /// As `start_with_looper`, with a finished song to play along with on top of everything.
    pub fn start_with_backing(
        opts: AudioOptions,
        params: Arc<Params>,
        mut tap: rtrb::Producer<f32>,
        mut listen: rtrb::Producer<f32>,
        display: rtrb::Producer<f32>,
        looper: Option<LoopAudio>,
        backing: Option<BackingAudio>,
    ) -> Result<Self> {
        if opts.emulated {
            let stats = Arc::new(Stats::default());
            let process = Process::new(opts.sample_rate, params, display, looper, backing);
            let loop_state = process.loop_state();
            let emulated = Emulated::start(process, tap, listen, stats.clone());
            return Ok(Self {
                _backend: Backend::Emulated(emulated),
                sample_rate: opts.sample_rate,
                mic_name: "emulated".into(),
                mic_source: MicSource::Builtin,
                bluetooth: false,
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

        let in_dev =
            devices::input_device(&host, opts.mic_source, rate).ok_or_else(|| Error::Audio("no microphone".into()))?;
        let in_ch = in_dev.default_input_config().map(|c| c.channels()).unwrap_or(1).clamp(1, 2) as usize;
        let (mut mic_tx, mut mic_rx) = rtrb::RingBuffer::<f32>::new(MAX_FRAMES * 2);
        let mic_fed = Arc::new(AtomicBool::new(false));
        let (fed, in_stats) = (mic_fed.clone(), stats.clone());
        let input = in_dev
            .build_input_stream(
                config(&opts, in_ch as u16),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    in_stats.input_burst.fetch_max(data.len() / in_ch, Ordering::Relaxed);
                    fed.store(true, Ordering::Relaxed);
                    let clipped = data.iter().filter(|s| s.abs() >= CLIPPED).count();
                    if clipped > 0 {
                        in_stats.input_clipped.fetch_add(clipped, Ordering::Relaxed);
                    }
                    for frame in data.chunks(in_ch) {
                        let mono = frame.iter().sum::<f32>() / in_ch as f32;
                        let _ = mic_tx.push(mono);
                        let _ = tap.push(mono);
                        let _ = listen.push(mono);
                    }
                },
                on_error(&stats, "input"),
                None,
            )
            .map_err(|e| Error::Audio(format!("microphone: {e}")))?;
        input.play().map_err(|e| Error::Audio(format!("microphone: {e}")))?;
        let desc = in_dev.description().ok();
        let mic_source = desc.as_ref().and_then(devices::mic_source_of).unwrap_or(MicSource::Builtin);
        let mic_name = desc.map_or_else(|| "?".into(), |d| d.name().to_string());

        let out_ch = 2usize;
        let mut process = Process::new(rate, params, display, looper, backing);
        let loop_state = process.loop_state();
        let mut mic = vec![0.0f32; MAX_FRAMES];
        let mut mic_last = 0.0f32;
        let (mut out_max, mut out_run) = (0usize, 0usize);
        let out_stats = stats.clone();
        let output = out_dev
            .build_output_stream(
                config(&opts, out_ch as u16),
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let frames = data.len() / out_ch;
                    // Keep the delay bounded: drop what piled up beyond three of the largest bursts of either
                    // stream. An output burst is what it takes between two mic callbacks: one large callback
                    // or several small ones back to back.
                    if mic_fed.swap(false, Ordering::Relaxed) {
                        out_run = 0;
                    }
                    out_run += frames;
                    out_max = out_max.max(out_run);
                    out_stats.output_burst.fetch_max(frames, Ordering::Relaxed);
                    let keep = out_max.max(out_stats.input_burst.load(Ordering::Relaxed)) * 3;
                    for _ in 0..mic_rx.slots().saturating_sub(keep) {
                        let _ = mic_rx.pop();
                    }
                    out_stats.backlog.store(mic_rx.slots(), Ordering::Relaxed);
                    // Short of a whole callback: hold the mic once so a backlog builds up, instead of a gap at the
                    // end of every callback.
                    let starved = mic_rx.slots() < frames;
                    for chunk in data.chunks_mut(MAX_FRAMES * out_ch) {
                        let n = chunk.len() / out_ch;
                        for s in &mut mic[..n] {
                            // A gap fades out instead of dropping to zero, which would click.
                            let fade = mic_last * 0.995;
                            *s = if starved { fade } else { mic_rx.pop().unwrap_or(fade) };
                            mic_last = *s;
                        }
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
            stats,
            loop_state,
        })
    }
}
