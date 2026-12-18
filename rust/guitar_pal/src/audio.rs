//! Audio devices and the duplex stream. From glo-mobile's `glo-core/src/audio.rs`, by the same author.

mod devices;
mod duplex;

pub use devices::{MicSource, headphones_connected};
pub use duplex::{Audio, AudioOptions, Stats};
