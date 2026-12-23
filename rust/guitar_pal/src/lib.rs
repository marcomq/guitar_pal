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
//! take       the record button: listen, find the loop (fx::repeat), cut it, play it on in time
//! song       songs on disk: a folder with song.json and one WAV per loop
//! export     a part or the whole song as a WAV file, rendered faster than it plays
//! import     a finished song from a WAV or MP3 file: its sections, kept whole or turned into parts
//! backing    plays such a song beside the loops: commands to the audio thread, old songs back
//! remote     the connection of a phone and a Mac over ZeroMQ, only with the feature `share`
//! music      the mq-bridge middleware `music`: audio chunks → notes, chords, beats on [music.events]
//! ```
//!
//! The sound itself never goes through mq-bridge: microphone → ring → `fx::Chain` → loudspeaker, all inside
//! the audio callbacks. The DSP is the crate `fx`; the Godot node is the crate `guitar_godot`. Only the
//! emulated device for tests (`audio::memory`) takes the microphone from a topic and plays onto one.

pub mod audio;
mod backing;
pub mod control;
#[cfg(feature = "voice")]
pub mod downloader;
mod engine;
mod export;
mod guard;
pub mod import;
mod listen;
pub mod looper;
pub mod music;
mod platform;
#[cfg(feature = "share")]
pub mod remote;
pub mod song;
#[cfg(feature = "voice")]
mod speech;
mod take;
#[cfg(feature = "voice")]
mod vad;
pub mod voice;

pub use audio::MicSource;
pub use control::{Command, Status, VoiceStatus};
pub use engine::{Guitar, Info};
pub use export::Export;
pub use fx::Params;
pub use fx::backing::{BackingCommand, BackingSnapshot};
pub use fx::params::KNOBS;
pub use import::{Import, Part, Sheet};
pub use looper::{LoopAction, LoopStatus};
pub use music::Music;
pub use take::TakeSettings;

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

impl From<song_parts::Error> for Error {
    fn from(e: song_parts::Error) -> Self {
        Self::Song(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Sets up logging where the platform needs it (Android: stderr to logcat); once, before anything else.
pub fn init() {
    platform::init_log();
}
