//! Guitar Pal: a guitar effect for the phone, microphone in, loudspeaker or headphones out.
//!
//! ```text
//! engine     Guitar::start: audio, control routes and the threads beside them   ← start reading here
//! audio      cpal duplex: the output callback pulls the microphone through fx::Chain
//! control    mq-bridge: commands in, reports out (the diagram is there)
//! headphones watches whether headphones are connected
//! listen     the listening thread: dry microphone → 16 kHz chunks on [audio.mic]
//! looper     the looper's control side: slot names, buffers, reports on [loop.status]
//! take       the record button: listen, find the loop (fx::repeat), cut it, play it on in time
//! latency    measures how late the microphone hears the output
//! song       songs on disk: a folder with song.json and one WAV per loop
//! export     a part or the whole song as a WAV file, rendered faster than it plays
//! import     a finished song from a WAV or MP3 file: its sections, kept whole or turned into parts
//! backing    plays such a song beside the loops: commands to the audio thread, old songs back
//! music      the mq-bridge middleware `music`: audio chunks → notes, chords, beats on [music.events]
//! ```
//!
//! The sound itself never goes through mq-bridge: microphone → ring → `fx::Chain` → loudspeaker, all inside
//! the audio callbacks. The DSP is the crate `fx`; the Godot node is the crate `guitar_godot`. Only the
//! emulated device for tests (`audio::memory`) takes the microphone from a topic and plays onto one.

pub mod audio;
mod backing;
pub mod control;
mod engine;
mod export;
mod headphones;
pub mod import;
mod latency;
mod listen;
pub mod looper;
pub mod music;
mod platform;
pub mod song;
mod take;

pub use audio::MicSource;
pub use control::Command;
pub use engine::{Guitar, Info};
pub use export::Export;
pub use fx::Params;
pub use fx::backing::BackingCommand;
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
