//! The two threads at the other end of the desk: the audio callback, and the reporter on `[loop.status]`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use fx::looper::{LoopCommand, LoopEvent, Sink};
use mq_bridge::Publisher;

use super::LoopStatus;

const IDLE: Duration = Duration::from_millis(5);

/// The audio thread's ends of the rings, for `Audio::start_with_looper`.
pub struct LoopAudio {
    pub(super) commands: rtrb::Consumer<(LoopCommand, u64)>,
    pub(super) events: rtrb::Producer<LoopEvent>,
    pub(super) freed: rtrb::Producer<Box<[f32]>>,
    pub(super) exported: rtrb::Producer<Exported>,
    pub(super) captured: rtrb::Producer<(u64, Box<[f32]>)>,
}

/// A loop copied out of the looper: its slot, the stereo audio and how many frames of it hold the loop.
pub type Exported = (usize, Box<[f32]>, u64, u64);

impl LoopAudio {
    /// The commands that came in since the last callback, each with how many frames ago it was meant.
    pub fn next_command(&mut self) -> Option<(LoopCommand, u64)> {
        self.commands.pop().ok()
    }
}

impl Sink for LoopAudio {
    fn event(&mut self, e: LoopEvent) {
        let _ = self.events.push(e);
    }

    fn free(&mut self, buffer: Box<[f32]>) {
        // Full only if the reporter stopped: then leak it rather than free on the audio thread.
        if let Err(rtrb::PushError::Full(b)) = self.freed.push(buffer) {
            std::mem::forget(b);
        }
    }

    fn exported(&mut self, slot: usize, audio: Box<[f32]>, frames: u64, revision: u64) {
        if let Err(rtrb::PushError::Full((_, b, _, _))) = self.exported.push((slot, audio, frames, revision)) {
            std::mem::forget(b);
        }
    }

    fn captured(&mut self, from: u64, audio: Box<[f32]>) {
        if let Err(rtrb::PushError::Full((_, b))) = self.captured.push((from, audio)) {
            std::mem::forget(b);
        }
    }
}

/// The reporter's ends: what the looper says, and the buffers it is done with.
pub struct LoopReports {
    pub(super) events: rtrb::Consumer<LoopEvent>,
    pub(super) freed: rtrb::Consumer<Box<[f32]>>,
}

/// Publishes what the looper reports on `[loop.status]` and drops the buffers it let go.
pub(crate) struct Reporter {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Reporter {
    pub fn start(mut reports: LoopReports, status: Publisher) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("guitar-loop".into())
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    while reports.freed.pop().is_ok() {}
                    let mut idle = true;
                    while let Ok(e) = reports.events.pop() {
                        idle = false;
                        if let Err(e) = status.blocking_send(LoopStatus::from(e).to_message()) {
                            eprintln!("guitar_pal: loop status: {e}");
                        }
                    }
                    if idle {
                        std::thread::sleep(IDLE);
                    }
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
