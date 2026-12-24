//! Watches whether headphones are connected and says so on `[fx.control]` (`Command::Headphones`). The emulated
//! device has no watcher: there the test sends the command.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use mq_bridge::Publisher;

use crate::audio::headphones_connected;
use crate::control::Command;

const EVERY: Duration = Duration::from_secs(2);

pub(crate) struct Headphones {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Headphones {
    pub fn watch(commands: Publisher) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("guitar-headphones".into())
            .spawn(move || {
                let mut said = None;
                while !stopped.load(Ordering::Relaxed) {
                    let connected = headphones_connected();
                    if said != Some(connected) {
                        match commands.blocking_send(Command::Headphones { connected }.to_message()) {
                            Ok(_) => said = Some(connected),
                            Err(e) => eprintln!("guitar_pal: headphones: {e}"),
                        }
                    }
                    std::thread::park_timeout(EVERY);
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Headphones {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}
