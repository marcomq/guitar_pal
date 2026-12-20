//! The feedback guard's thread: reads the microphone tap, finds howling (`fx::howl::Detector`), sets the
//! notches (`fx::howl::Suppressor` → `fx::Params`) and reports changes on `[fx.status]`. With headphones there
//! is no acoustic loop, so it stands aside.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fx::Params;
use fx::howl::{Detector, Slot, Suppressor};
use fx::params::NOTCHES;
use mq_bridge::Publisher;

use crate::audio::headphones_connected;
use crate::control::Status;

const CHUNK: usize = 1024;
const IDLE: Duration = Duration::from_millis(5);
const HEADPHONES_EVERY: Duration = Duration::from_secs(2);

pub(crate) struct Guard {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Guard {
    pub fn start(sample_rate: u32, params: Arc<Params>, tap: rtrb::Consumer<f32>, status: Publisher) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("guitar-guard".into())
            .spawn(move || run(sample_rate, &params, tap, &status, &stopped))
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(sample_rate: u32, params: &Params, mut tap: rtrb::Consumer<f32>, status: &Publisher, stop: &AtomicBool) {
    let mut detector = Detector::new(sample_rate as f32);
    let mut suppressor = Suppressor::default();
    let dt = detector.hop_seconds();
    let mut buf = [0.0f32; CHUNK];
    let mut on = None;
    let mut checked = Instant::now() - HEADPHONES_EVERY;
    let mut reported = Reported::default();
    let mut tuned = f32::NAN;
    let report = |s: Status| {
        if let Err(e) = status.blocking_send(s.to_message()) {
            eprintln!("guitar_pal: status: {e}");
        }
    };

    while !stop.load(Ordering::Relaxed) {
        if checked.elapsed() >= HEADPHONES_EVERY {
            checked = Instant::now();
            let now = headphones_connected() != Some(true);
            if on != Some(now) {
                on = Some(now);
                params.speaker.set(if now { 1.0 } else { 0.0 });
                suppressor.clear();
                suppressor.apply(params);
                report(Status::Guard { on: now });
            }
        }
        let n = tap.slots().min(CHUNK);
        if n == 0 {
            std::thread::sleep(IDLE);
            continue;
        }
        for s in &mut buf[..n] {
            *s = tap.pop().unwrap_or(0.0);
        }
        if on != Some(true) {
            continue;
        }
        // Without the guitar in the speaker there is no loop to howl: what the mic hears back is the loops.
        if params.monitor.get() <= 0.5 {
            if !reported.is_quiet() {
                suppressor.clear();
                suppressor.apply(params);
                reported.update(&suppressor, report);
            }
            continue;
        }
        let strength = params.guard_strength.get();
        if strength != tuned {
            tuned = strength;
            detector.set_strength(strength);
            suppressor.set_strength(strength);
        }
        detector.push(&buf[..n], |howls| {
            howls.iter().for_each(|h| suppressor.howl(h));
            suppressor.tick(dt);
        });
        suppressor.apply(params);
        reported.update(&suppressor, report);
    }
    suppressor.clear();
    suppressor.apply(params);
}

/// What the UI was last told, so it hears of new and deeper notches, releases and the duck, but not of every
/// fraction of a dB while a notch flattens out.
#[derive(Default)]
struct Reported {
    slots: [Option<Slot>; NOTCHES],
    ducked: bool,
}

impl Reported {
    fn is_quiet(&self) -> bool {
        !self.ducked && self.slots.iter().all(Option::is_none)
    }

    fn update(&mut self, s: &Suppressor, report: impl Fn(Status)) {
        for (old, new) in self.slots.iter_mut().zip(s.slots()) {
            match (*old, *new) {
                (None, Some(n)) => report(Status::Notch { freq: n.freq, depth_db: n.depth_db }),
                // A new howl took the slot over, or the notch moved with its howl: the old one is gone.
                (Some(o), Some(n)) if n.freq != o.freq => {
                    report(Status::Released { freq: o.freq });
                    report(Status::Notch { freq: n.freq, depth_db: n.depth_db });
                }
                (Some(o), Some(n)) if n.depth_db > o.depth_db => {
                    report(Status::Notch { freq: n.freq, depth_db: n.depth_db })
                }
                (Some(o), None) => report(Status::Released { freq: o.freq }),
                _ => {}
            }
            *old = *new;
        }
        let ducked = s.duck_db() < 0.0;
        if ducked != self.ducked {
            self.ducked = ducked;
            report(Status::Duck { db: s.duck_db() });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use fx::howl::Howl;

    use super::*;

    fn reports(reported: &mut Reported, s: &Suppressor) -> Vec<Status> {
        let out = RefCell::new(Vec::new());
        reported.update(s, |st| out.borrow_mut().push(st));
        out.into_inner()
    }

    #[test]
    fn a_notch_that_makes_way_is_reported_released() {
        let mut s = Suppressor::default();
        let mut reported = Reported::default();
        let freqs: Vec<f32> = (0..NOTCHES as i32).map(|i| 200.0 * 1.2f32.powi(i)).collect();
        for &freq in &freqs {
            s.howl(&Howl { freq, level_db: -10.0 });
        }
        assert_eq!(reports(&mut reported, &s).len(), NOTCHES);

        s.howl(&Howl { freq: 5000.0, level_db: -10.0 });
        let r = reports(&mut reported, &s);
        let released: Vec<f32> =
            r.iter().filter_map(|st| if let Status::Released { freq } = st { Some(*freq) } else { None }).collect();
        assert_eq!(released.len(), 1, "{r:?}");
        assert!(freqs.contains(&released[0]), "{r:?}");
        assert!(r.iter().any(|st| matches!(st, Status::Notch { freq, .. } if *freq == 5000.0)), "{r:?}");
    }
}
