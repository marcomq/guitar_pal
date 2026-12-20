//! An emulated audio device on mq-bridge memory topics, for tests and offline runs without a phone:
//!
//! ```text
//!   [audio.in] mono f32 at the device rate ──► thread: taps, Process (Chain + looper) ──► [audio.out] stereo f32
//! ```
//!
//! Time moves only with the input: every frame in gives one frame out, so whoever feeds `[audio.in]` sets the
//! pace (real time or faster). The taps for the guard and the listening thread are fed as by the microphone.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use mq_bridge::models::MemoryConfig;
use mq_bridge::{CanonicalMessage, get_or_create_channel};

use super::Stats;
use super::duplex::CLIPPED;
use super::process::{MAX_FRAMES, Process};

/// Mono microphone, little-endian f32 at the device rate (see `pcm`).
pub const IN: &str = "audio.in";
/// Stereo output, interleaved little-endian f32.
pub const OUT: &str = "audio.out";
/// Blocks a topic holds: at 512 frames a block, 40 s at 48 kHz.
pub const CAPACITY: usize = 4096;

/// Samples as little-endian f32 bytes, the payload on `IN` and `OUT`.
pub fn pcm(samples: &[f32]) -> CanonicalMessage {
    CanonicalMessage::new(samples.iter().flat_map(|s| s.to_le_bytes()).collect(), None)
}

/// The samples of a message from `IN` or `OUT`.
pub fn samples(message: &CanonicalMessage) -> Vec<f32> {
    message.payload.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

pub struct Emulated {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Emulated {
    pub fn start(
        mut process: Process,
        mut tap: rtrb::Producer<f32>,
        mut listen: rtrb::Producer<f32>,
        stats: Arc<Stats>,
    ) -> Self {
        let input = get_or_create_channel(&MemoryConfig::new(IN, Some(CAPACITY)));
        let output = get_or_create_channel(&MemoryConfig::new(OUT, Some(CAPACITY)));
        input.drain_messages();
        output.drain_messages();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::Builder::new()
            .name("audio-emulated".into())
            .spawn(move || {
                let mut out = Vec::with_capacity(2 * MAX_FRAMES);
                while !stopping.load(Ordering::Relaxed) {
                    let Ok(batch) = input.receiver.try_recv() else {
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    };
                    for message in batch {
                        for block in samples(&message).chunks(MAX_FRAMES) {
                            stats.input_burst.fetch_max(block.len(), Ordering::Relaxed);
                            stats.output_burst.fetch_max(block.len(), Ordering::Relaxed);
                            let clipped = block.iter().filter(|s| s.abs() >= CLIPPED).count();
                            stats.input_clipped.fetch_add(clipped, Ordering::Relaxed);
                            for &s in block {
                                let _ = tap.push(s);
                                let _ = listen.push(s);
                            }
                            process.run(block);
                            out.clear();
                            for i in 0..block.len() {
                                out.extend([process.left[i], process.right[i]]);
                            }
                            // Every frame in gives one out: wait for the reader rather than drop a block.
                            let mut batch = vec![pcm(&out)];
                            while let Err(e) = output.sender.try_send(batch) {
                                if !e.is_full() || stopping.load(Ordering::Relaxed) {
                                    break;
                                }
                                batch = e.into_inner();
                                std::thread::sleep(Duration::from_millis(1));
                            }
                        }
                    }
                }
            })
            .expect("spawn the emulated audio thread");
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for Emulated {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
