//! The `music` middleware: on a route's output, it listens to 16 kHz mono audio chunks (`fx::listen`) and
//! sends on what was played, as JSON `Music`, instead of the audio. The chunks are read as mq-bridge-onnx reads
//! audio (`pcm_message`), so a WAV file decoded by its `onnx` middleware (`decode: wav, resample_to: 16000`)
//! can be listened to the same way:
//!
//! ```yaml
//! output:
//!   middlewares:
//!     - custom: { name: music, config: { frames: true } }
//!   memory: { topic: music.events }
//! ```
//!
//! It keeps state from chunk to chunk, so it asks the route for one batch at a time, in order.

use std::any::Any;
use std::sync::{Arc, Mutex, Once};

use async_trait::async_trait;
use fx::chord::{Quality, note_name};
use fx::listen::{Analyzer, Event, RATE};
use mq_bridge::anyhow::{self, anyhow};
use mq_bridge::traits::{CustomMiddlewareFactory, MessageConsumer, MessagePublisher, PublisherError};
use mq_bridge::{CanonicalMessage, SentBatch};
use serde::{Deserialize, Serialize};

pub const NAME: &str = "music";
const DTYPE: &str = "tensor_dtype";
const SHAPE: &str = "tensor_shape";
const SAMPLE_RATE: &str = "audio_sample_rate";

/// What travels on `[music.events]`. `at` is in seconds since the route's first chunk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Music {
    /// A note or chord was struck.
    Onset {
        at: f32,
    },
    /// A single note began; `cents` off the tempered pitch of `midi` (69 = A4).
    Note {
        at: f32,
        midi: u8,
        name: String,
        freq: f32,
        cents: f32,
    },
    NoteOff {
        at: f32,
        midi: u8,
    },
    /// Another chord sounds: `root` 0 = C. All `None`: no chord any more.
    Chord {
        at: f32,
        name: Option<String>,
        root: Option<u8>,
        quality: Option<String>,
        score: f32,
    },
    Beat {
        at: f32,
        bpm: f32,
    },
    /// No beat any more.
    BeatOff {
        at: f32,
    },
    /// The numbers behind the events, every 64 ms; only with `frames: true`.
    Frame {
        at: f32,
        level_db: f32,
        freq: Option<f32>,
        clarity: f32,
        chroma: [f32; 12],
        flux: f32,
        bpm: Option<f32>,
    },
}

impl Music {
    fn from_event(e: Event) -> Self {
        match e {
            Event::Onset { at } => Music::Onset { at },
            Event::Note { at, midi, freq, cents } => Music::Note { at, midi, name: note_name(midi), freq, cents },
            Event::NoteOff { at, midi } => Music::NoteOff { at, midi },
            Event::Chord { at, chord, score } => Music::Chord {
                at,
                name: chord.map(|c| c.name()),
                root: chord.map(|c| c.root),
                quality: chord.map(|c| quality_name(c.quality).into()),
                score,
            },
            Event::Beat { at, bpm } => Music::Beat { at, bpm },
            Event::BeatOff { at } => Music::BeatOff { at },
            Event::Frame(f) => Music::Frame {
                at: f.at,
                level_db: f.level_db,
                freq: f.freq,
                clarity: f.clarity,
                chroma: f.chroma,
                flux: f.flux,
                bpm: f.bpm,
            },
        }
    }

    pub fn to_message(&self) -> CanonicalMessage {
        CanonicalMessage::from(serde_json::to_string(self).unwrap_or_default())
    }
}

fn quality_name(q: Quality) -> &'static str {
    match q {
        Quality::Major => "major",
        Quality::Minor => "minor",
        Quality::Seventh => "seventh",
        Quality::Major7 => "major7",
        Quality::Minor7 => "minor7",
        Quality::Power => "power",
        Quality::Diminished => "diminished",
        Quality::Sus4 => "sus4",
    }
}

/// Mono audio at 16 kHz as the middleware, and mq-bridge-onnx, read it: little-endian float32 samples.
pub fn pcm_message(pcm: &[f32]) -> CanonicalMessage {
    CanonicalMessage::new(pcm.iter().flat_map(|s| s.to_le_bytes()).collect(), None)
        .with_metadata_kv(DTYPE, "float32")
        .with_metadata_kv(SHAPE, pcm.len().to_string())
        .with_metadata_kv(SAMPLE_RATE, (RATE as u32).to_string())
}

/// Makes `music` known to mq-bridge in this process; once is enough, more calls do nothing.
pub fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if let Err(e) = mq_bridge::extensions::register_middleware_factory(NAME, Arc::new(Factory)) {
            eprintln!("guitar_pal: {e}");
        }
    });
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    /// Also send a `Music::Frame` every 64 ms.
    #[serde(default)]
    frames: bool,
}

#[derive(Debug)]
struct Factory;

#[async_trait]
impl CustomMiddlewareFactory for Factory {
    async fn apply_consumer(
        &self,
        _consumer: Box<dyn MessageConsumer>,
        route_name: &str,
        _config: &serde_json::Value,
    ) -> anyhow::Result<Box<dyn MessageConsumer>> {
        Err(anyhow!("route {route_name}: `{NAME}` goes on the output"))
    }

    async fn apply_publisher(
        &self,
        publisher: Box<dyn MessagePublisher>,
        _route_name: &str,
        config: &serde_json::Value,
    ) -> anyhow::Result<Box<dyn MessagePublisher>> {
        let config: Config = if config.is_null() { Config::default() } else { serde_json::from_value(config.clone())? };
        Ok(Box::new(Listener { inner: publisher, frames: config.frames, analyzer: Mutex::new(Analyzer::new()) }))
    }
}

struct Listener {
    inner: Box<dyn MessagePublisher>,
    frames: bool,
    analyzer: Mutex<Analyzer>,
}

impl Listener {
    fn listen(&self, messages: &[CanonicalMessage]) -> Result<Vec<CanonicalMessage>, PublisherError> {
        let mut analyzer = self.analyzer.lock().map_err(|_| rejected("analyzer lock poisoned"))?;
        let mut out = Vec::new();
        for msg in messages {
            if let Some(rate) = msg.get_metadata(SAMPLE_RATE)
                && rate.parse::<f32>().ok() != Some(RATE)
            {
                return Err(rejected(format!(
                    "audio at {rate} Hz; `{NAME}` takes {RATE} Hz (onnx middleware: `resample_to: 16000`)"
                )));
            }
            if let Some(dtype) = msg.get_metadata(DTYPE)
                && dtype != "float32"
            {
                return Err(rejected(format!("{dtype} samples; `{NAME}` takes float32")));
            }
            let pcm: Vec<f32> = msg.payload.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            analyzer.push(&pcm, |e| {
                if self.frames || !matches!(e, Event::Frame(_)) {
                    out.push(Music::from_event(e).to_message());
                }
            });
        }
        Ok(out)
    }
}

#[async_trait]
impl MessagePublisher for Listener {
    async fn send_batch(&self, messages: Vec<CanonicalMessage>) -> Result<SentBatch, PublisherError> {
        let out = self.listen(&messages)?;
        if out.is_empty() {
            return Ok(SentBatch::Ack);
        }
        if let SentBatch::Partial { failed, .. } = self.inner.send_batch(out).await?
            && let Some((_, e)) = failed.into_iter().next()
        {
            return Err(e);
        }
        Ok(SentBatch::Ack)
    }

    fn requires_ordered_publish(&self) -> bool {
        true
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn rejected(e: impl std::fmt::Display) -> PublisherError {
    PublisherError::NonRetryable(anyhow!("{NAME}: {e}"))
}
