//! Audio devices and the duplex stream. From glo-mobile's `glo-core/src/audio.rs`, by the same author.
//! `memory` is an emulated device on mq-bridge memory topics, for tests without a phone.

mod devices;
mod duplex;
pub mod memory;
mod process;

pub use devices::{MicSource, headphones_connected, mic_sources};
pub use duplex::{Audio, AudioOptions, Stats};
pub use memory::{IN, OUT};
