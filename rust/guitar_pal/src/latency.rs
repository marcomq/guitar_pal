//! Measuring the latency: a `Probe` goes to the audio thread, which plays and records it, and comes back.

use std::time::{Duration, Instant};

use fx::latency::Probe;

use crate::{Error, Result};

/// The control side.
pub(crate) struct LatencyDesk {
    probes: rtrb::Producer<Box<Probe>>,
    done: rtrb::Consumer<Box<Probe>>,
}

/// The audio thread's side.
pub struct LatencyAudio {
    probes: rtrb::Consumer<Box<Probe>>,
    done: rtrb::Producer<Box<Probe>>,
    running: Option<Box<Probe>>,
}

impl LatencyDesk {
    pub fn new() -> (Self, LatencyAudio) {
        let (probes, probes_rx) = rtrb::RingBuffer::new(1);
        let (done_tx, done) = rtrb::RingBuffer::new(1);
        (Self { probes, done }, LatencyAudio { probes: probes_rx, done: done_tx, running: None })
    }

    /// Plays the test tones and waits for them; the latency in ms, `None` when they were not heard clearly.
    pub fn measure(&mut self, rate: f32) -> Result<Option<f32>> {
        let gone = || Error::Audio("it stopped meanwhile, please try again".into());
        while self.done.pop().is_ok() {}
        let probe = Box::new(Probe::new(rate));
        let deadline = Instant::now() + Duration::from_secs_f32(probe.seconds() + 5.0);
        self.probes.push(probe).map_err(|_| gone())?;
        while Instant::now() < deadline && !self.probes.is_abandoned() {
            if let Ok(probe) = self.done.pop() {
                return Ok(probe.latency_ms());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(gone())
    }
}

impl LatencyAudio {
    /// While a measurement runs, only its tones come out.
    pub(crate) fn run(&mut self, mic: &[f32], left: &mut [f32], right: &mut [f32]) {
        if self.running.is_none() && self.done.slots() > 0 {
            self.running = self.probes.pop().ok();
        }
        if let Some(probe) = &mut self.running
            && probe.run(mic, left, right)
            && let Some(probe) = self.running.take()
        {
            let _ = self.done.push(probe);
        }
    }
}
