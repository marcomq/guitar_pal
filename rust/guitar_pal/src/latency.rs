//! Measuring the latency: a `Probe` goes to the audio thread, which plays and records it, and comes back.

use std::time::{Duration, Instant};

use fx::latency::Probe;

use crate::{Error, Result};

/// Numbered: one given up may still come back, and does not answer the next.
type Numbered = (u64, Box<Probe>);

/// The control side.
pub(crate) struct LatencyDesk {
    probes: rtrb::Producer<Numbered>,
    done: rtrb::Consumer<Numbered>,
    /// The number of the last probe.
    last: u64,
}

/// The audio thread's side.
pub struct LatencyAudio {
    probes: rtrb::Consumer<Numbered>,
    done: rtrb::Producer<Numbered>,
    running: Option<Numbered>,
}

impl LatencyDesk {
    pub fn new() -> (Self, LatencyAudio) {
        let (probes, probes_rx) = rtrb::RingBuffer::new(1);
        let (done_tx, done) = rtrb::RingBuffer::new(1);
        (Self { probes, done, last: 0 }, LatencyAudio { probes: probes_rx, done: done_tx, running: None })
    }

    /// Plays the test tones and waits for them; the latency in ms, `None` when they were not heard clearly.
    pub fn measure(&mut self, rate: f32) -> Result<Option<f32>> {
        let gone = || Error::Audio("it stopped meanwhile, please try again".into());
        self.last += 1;
        let probe = Box::new(Probe::new(rate));
        let deadline = Instant::now() + Duration::from_secs_f32(probe.seconds() + 5.0);
        // One that was given up may block the way: the audio starts none while an answer waits.
        while self.done.pop().is_ok() {}
        self.probes.push((self.last, probe)).map_err(|_| gone())?;
        while Instant::now() < deadline && !self.probes.is_abandoned() {
            if let Ok((number, probe)) = self.done.pop() {
                if number != self.last {
                    continue;
                }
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
        if let Some((_, probe)) = &mut self.running
            && probe.run(mic, left, right)
            && let Some(probe) = self.running.take()
        {
            let _ = self.done.push(probe);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks until `audio` has finished a probe that hears itself one block late.
    fn play(audio: &mut LatencyAudio, heard: bool) {
        let (mut mic, mut left, mut right) = ([0.0; 480], [0.0; 480], [0.0; 480]);
        while audio.running.is_none() {
            std::thread::sleep(Duration::from_millis(1));
            audio.run(&mic, &mut left, &mut right);
        }
        while audio.running.is_some() {
            if heard {
                mic = left;
            }
            audio.run(&mic, &mut left, &mut right);
        }
    }

    #[test]
    fn two_measurements_given_up_do_not_block_all_that_follow() {
        let (mut desk, mut audio) = LatencyDesk::new();
        let mut give_up = |number| desk.probes.push((number, Box::new(Probe::new(48_000.0)))).ok().unwrap();
        give_up(1);
        audio.run(&[0.0; 480], &mut [0.0; 480], &mut [0.0; 480]);
        give_up(2);
        play(&mut audio, false);
        assert!(desk.measure(48_000.0).is_err(), "the second one is still in the way");
        play(&mut audio, false);
        desk.last = 2;
        let measured = std::thread::spawn(move || desk.measure(48_000.0));
        play(&mut audio, true);
        assert!(measured.join().unwrap().unwrap().is_some());
    }

    #[test]
    fn a_measurement_given_up_does_not_answer_the_next_one() {
        let (mut desk, mut audio) = LatencyDesk::new();
        desk.probes.push((desk.last, Box::new(Probe::new(48_000.0)))).ok().unwrap();
        audio.run(&[0.0; 480], &mut [0.0; 480], &mut [0.0; 480]);
        let measured = std::thread::spawn(move || desk.measure(48_000.0));
        play(&mut audio, false);
        play(&mut audio, true);
        let ms = measured.join().unwrap().unwrap().expect("heard");
        assert!((ms - 10.0).abs() < 0.1, "{ms} ms");
    }
}
