//! DAW actions shared by the local UI and paired controllers.
mod ableton;
pub(crate) use ableton::Ableton;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Command {
    Play,
    Stop,
    Metronome(bool),
    Tempo(f32),
    Take { song: String, track: i32 },
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Status {
    pub playing: bool,
    pub recording: bool,
    pub tempo: f32,
    pub metronome: bool,
    pub clip: String,
}
