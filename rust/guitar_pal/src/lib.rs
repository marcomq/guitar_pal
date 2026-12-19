//! Guitar Pal: a guitar effect for the phone, microphone in, loudspeaker or headphones out.
//!
//! ```text
//! engine     Guitar::start: audio, control routes and the feedback guard together   ← start reading here
//! audio      cpal duplex: the output callback pulls the microphone through fx::Chain
//! control    mq-bridge: knob commands in, status reports out (the diagram is there)
//! guard      the feedback guard's thread: howl detection → notches
//! listen     the listening thread: dry microphone → 16 kHz chunks on [audio.mic]
//! looper     the looper's control side: slot names, buffers, reports on [loop.status]
//! voice      voice commands as text: German and English words → Commands
//! speech     the voice thread: VAD → Parakeet (mq-bridge-onnx) → voice → [fx.control], reports on [voice.status]
//! vad        Silero VAD and the segmenter: where an utterance starts and ends
//! downloader the voice models, fetched once and checked by sha256
//! song       songs on disk: a folder with song.json and one WAV per loop
//! music      the mq-bridge middleware `music`: audio chunks → notes, chords, beats on [music.events]
//! ```
//!
//! The sound itself never goes through mq-bridge: microphone → ring → `fx::Chain` → loudspeaker, all inside
//! the audio callbacks. The DSP is the crate `fx`; the Godot node is the crate `guitar_godot`.

pub mod audio;
pub mod control;
pub mod downloader;
mod engine;
mod guard;
mod listen;
pub mod looper;
pub mod music;
mod platform;
pub mod song;
mod speech;
mod vad;
pub mod voice;

pub use audio::MicSource;
pub use control::{Command, Status};
pub use engine::{Guitar, Info};
pub use fx::Params;
pub use fx::params::KNOBS;
pub use looper::{LoopAction, LoopStatus};
pub use music::Music;
pub use speech::VoiceStatus;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("audio: {0}")]
    Audio(String),
    #[error("routes: {0}")]
    Routes(String),
    #[error("download: {0}")]
    Download(String),
    #[error("voice: {0}")]
    Voice(String),
    #[error("song: {0}")]
    Song(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Sets up logging where the platform needs it (Android: stderr to logcat); once, before anything else.
pub fn init() {
    platform::init_log();
}
