//! The record button. The first tap starts listening, the second ends it, whenever it comes: the loop is then
//! found in what was played (`fx::repeat`), cut and put into the next free slot, playing on where the player
//! is. The first loop sets the tempo; later ones are whole bars of it.
//!
//! ```text
//!   Command::Take ──► Desk ──► jobs ──► taker thread ──► LoopCommand::Capture ──► ring copy ──┐
//!                                          repeat::analyse, cut ◄────────────────────────────┘
//!                                          LoopCommand::Place ──► Looper: plays on, phase-aligned
//!   [loop.status] ◄── Listening, Hearing (live, every 2 s), Cutting, Took, Missed
//! ```
//!
//! In the fallback mode (`TakeSettings::fallback`) the button records as a classic looper does: a bar of
//! count-in, then whole bars until the second tap.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fx::clock::BarClock;
use fx::looper::{DEFAULT_TAKE_S, LoopCommand, LoopSnapshot, MAX_BARS, MAX_TAKE_S, SLOTS, seam_frames};
use fx::repeat::{self, Analysis, Choice, POST_ROLL_S, Search};
use mq_bridge::Publisher;
use serde::{Deserialize, Serialize};

use crate::looper::{Desk, LoopAction, LoopStatus};

/// A length within this many bars of a whole bar count is that bar count.
const SNAP_BARS: f32 = 0.15;
const HEARING_EVERY: Duration = Duration::from_secs(2);
/// Live detection begins once this much is played: two passes of the shortest loop.
const HEARING_FROM_S: f32 = 3.0;
/// How long a capture may take to come back, and more per second of it: the ring copies 2 s a callback.
const CAPTURE_WAIT: Duration = Duration::from_secs(3);
const CAPTURE_WAIT_PER_S: f32 = 0.05;
/// While listening, only this much is looked at: it is copied and analysed again every `HEARING_EVERY`.
const HEARING_S: f32 = 58.0;
const POLL: Duration = Duration::from_millis(5);

/// What the record button does; the UI keeps these (settings.cfg) and sends them on start.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TakeSettings {
    /// The first loop is rounded to whole bars (1, 2, 4, ...) of a tempo in the range; off: exactly as played.
    pub quantize: bool,
    /// Look for repetitions in the take and keep one pass.
    pub repeats: bool,
    pub beats_per_bar: u32,
    pub min_bpm: f32,
    pub max_bpm: f32,
    /// Count-in and whole bars instead of listening.
    pub fallback: bool,
    /// The tempo of the fallback mode's first loop.
    pub bpm: f32,
    /// The longest take, 1 to 30: of a longer one, only the end is kept. A minute costs 23 MB at 48 kHz.
    pub take_minutes: f32,
}

impl TakeSettings {
    fn take_seconds(&self) -> f32 {
        if self.take_minutes.is_finite() { (self.take_minutes * 60.0).clamp(60.0, MAX_TAKE_S) } else { DEFAULT_TAKE_S }
    }
}

impl Default for TakeSettings {
    fn default() -> Self {
        Self {
            quantize: true,
            repeats: true,
            beats_per_bar: 4,
            min_bpm: 80.0,
            max_bpm: 160.0,
            fallback: false,
            bpm: 120.0,
            take_minutes: DEFAULT_TAKE_S / 60.0,
        }
    }
}

pub(crate) enum Job {
    /// The record button.
    Tap,
    /// Records the part in this slot again: the new take replaces it and keeps its name.
    Retake(usize),
    /// The other length of the last take: one of its `choices` in bars.
    Choose(u32),
    Trim {
        slot: usize,
        start: u32,
        end: u32,
    },
    Settings(TakeSettings),
}

/// The last take, kept for `Job::Choose`.
struct Kept {
    slot: usize,
    stereo: Vec<f32>,
    from: u64,
    end: usize,
    analysis: Analysis,
    first: bool,
    choices: Vec<Choice>,
    /// The meter `choices` are whole bars of.
    beats_per_bar: u32,
    /// `Desk::generation` when the take began.
    generation: u64,
    edits: u64,
}

enum Armed {
    /// Listening since this frame; for `into` a slot, or else the first free one.
    Listening { from: u64, heard_at: Instant, into: Option<usize>, generation: u64 },
    /// Fallback: the looper records `slot`.
    Recording { slot: usize },
}

pub(crate) struct Taker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Taker {
    pub fn start(desk: Arc<Mutex<Desk>>, status: Publisher) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        lock(&desk).set_jobs(tx);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = Worker { desk, status, settings: TakeSettings::default(), armed: None, kept: None };
        let thread =
            std::thread::Builder::new().name("guitar-take".into()).spawn(move || worker.run(rx, &stopped)).ok();
        Self { stop, thread }
    }
}

impl Drop for Taker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn lock(desk: &Mutex<Desk>) -> std::sync::MutexGuard<'_, Desk> {
    desk.lock().unwrap_or_else(|e| e.into_inner())
}

struct Worker {
    desk: Arc<Mutex<Desk>>,
    status: Publisher,
    settings: TakeSettings,
    armed: Option<Armed>,
    kept: Option<Kept>,
}

impl Worker {
    fn run(mut self, jobs: Receiver<Job>, stop: &AtomicBool) {
        while !stop.load(Ordering::Relaxed) {
            match jobs.recv_timeout(Duration::from_millis(50)) {
                Ok(Job::Tap) => self.tap(None),
                Ok(Job::Retake(slot)) if self.armed.is_none() && slot < SLOTS => self.tap(Some(slot)),
                Ok(Job::Retake(_)) => {}
                Ok(Job::Choose(bars)) => self.choose(bars),
                Ok(Job::Trim { slot, start, end }) => self.trim(slot, start, end),
                Ok(Job::Settings(s)) => self.settings = s,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.fit_ring();
            self.hear();
        }
    }

    /// Brings the looper's ring to the length in the settings, but not under a take that is being listened to.
    fn fit_ring(&self) {
        if !matches!(self.armed, Some(Armed::Listening { .. })) {
            let _ = lock(&self.desk).set_take_seconds(self.settings.take_seconds());
        }
    }

    fn say(&self, s: LoopStatus) {
        if let Err(e) = self.status.blocking_send(s.to_message()) {
            eprintln!("guitar_pal: take status: {e}");
        }
    }

    fn state(&self) -> Option<(f32, LoopSnapshot)> {
        lock(&self.desk).attached().map(|(rate, state)| (rate, state.snapshot()))
    }

    fn tap(&mut self, into: Option<usize>) {
        let Some((rate, st)) = self.state() else { return };
        match self.armed.take() {
            None if st.recording.is_some() => {}
            // While the Mac plays, punch in on the shared grid without stopping playback.
            None if self.settings.fallback || {
                let desk = lock(&self.desk);
                desk.remote_output && (st.running || desk.remote_grid.is_some())
            } =>
            {
                self.record_fallback(&st, into)
            }
            None => {
                // Also when nothing plays: a loop may still be fading out, and the microphone would hear it.
                let _ = lock(&self.desk).command(LoopCommand::Stop);
                self.kept = None;
                let generation = lock(&self.desk).generation();
                self.armed = Some(Armed::Listening { from: st.frame, heard_at: Instant::now(), into, generation });
                self.say(LoopStatus::Listening);
            }
            Some(Armed::Listening { from, into, generation, .. }) => {
                self.finish(rate, from, st.frame, into, generation)
            }
            Some(Armed::Recording { slot }) => {
                let _ = lock(&self.desk).command(LoopCommand::FinishTake { slot });
            }
        }
    }

    fn record_fallback(&mut self, st: &LoopSnapshot, into: Option<usize>) {
        let Some(slot) = into.or_else(|| free_slot(st)) else {
            return self.say(LoopStatus::Missed { why: "full".into() });
        };
        let mut desk = lock(&self.desk);
        let grid = desk.remote_grid.filter(|_| desk.remote_output);
        let name = match into {
            Some(slot) => {
                let name = desk.slots().names()[slot].clone();
                let _ = desk.command(LoopCommand::Clear { slot });
                name
            }
            None => desk.name_new_part(slot, &st.slot_bars),
        };
        if alone(st, into) {
            if let Some((bpm, meter, downbeat)) = grid
                && let Some((rate, _)) = desk.attached()
            {
                let _ = desk.tempo(bpm, meter);
                let buffer = fx::looper::slot_buffer(rate, bpm, meter, desk.take_seconds());
                let record = match downbeat {
                    Some(downbeat) => LoopCommand::RecordAligned { slot, buffer, downbeat },
                    None => LoopCommand::Record { slot, buffer },
                };
                if desk.command(record).is_ok() {
                    (self.armed, self.kept) = (Some(Armed::Recording { slot }), None);
                }
                return;
            }
            let _ = desk.tempo(self.settings.bpm, self.settings.beats_per_bar);
        }
        if desk.act(LoopAction::Record, Some(&name)).is_ok() {
            (self.armed, self.kept) = (Some(Armed::Recording { slot }), None);
        }
    }

    /// While listening: what the take holds so far, every few seconds.
    fn hear(&mut self) {
        let Some(Armed::Listening { from, heard_at, into, generation }) = self.armed else { return };
        let Some((rate, st)) = self.state() else { return };
        if heard_at.elapsed() < HEARING_EVERY || ((st.frame - from) as f32) < HEARING_FROM_S * rate {
            return;
        }
        self.armed = Some(Armed::Listening { from, heard_at: Instant::now(), into, generation });
        let bpb = if alone(&st, into) { self.settings.beats_per_bar } else { st.beats_per_bar };
        let from = from.max(st.frame.saturating_sub((HEARING_S * rate) as u64));
        let Some(stereo) = self.capture(rate, from, st.frame) else { return };
        let mono = mono(&stereo);
        if let Some(a) = repeat::analyse(&mono, rate, mono.len(), &self.search(bpb)) {
            let c = a.best();
            self.say(LoopStatus::Hearing { bars: c.bars, passes: a.passes, bpm: c.bpm });
        }
    }

    /// The first loop is in the meter of the settings, later ones in that of the parts there are.
    fn search(&self, beats_per_bar: u32) -> Search {
        let s = &self.settings;
        Search { beats_per_bar, min_bpm: s.min_bpm, max_bpm: s.max_bpm, repeats: s.repeats }
    }

    /// The ring from frame `from` to `to`, stereo, once `to` is played.
    fn capture(&self, rate: f32, from: u64, to: u64) -> Option<Vec<f32>> {
        let frames = to.saturating_sub(from) as usize;
        if frames == 0 {
            return None;
        }
        lock(&self.desk).command(LoopCommand::Capture { from, into: vec![0.0; 2 * frames].into() }).ok()?;
        let unplayed = to.saturating_sub(self.state()?.1.frame) as f32;
        let wait = CAPTURE_WAIT + Duration::from_secs_f32((unplayed + frames as f32 * CAPTURE_WAIT_PER_S) / rate);
        let start = Instant::now();
        while start.elapsed() < wait {
            // A capture that timed out earlier may come back first: only this one counts.
            if let Some((got, pcm)) = lock(&self.desk).take_captured()
                && got == from
                && pcm.len() == 2 * frames
            {
                return Some(pcm.into_vec());
            }
            std::thread::sleep(POLL);
        }
        None
    }

    fn finish(&mut self, rate: f32, from: u64, end: u64, into: Option<usize>, generation: u64) {
        self.say(LoopStatus::Cutting);
        let to = end + (POST_ROLL_S * rate) as u64;
        let longest = lock(&self.desk).take_seconds();
        let from = from.max(to.saturating_sub((longest * rate) as u64));
        let Some(stereo) = self.capture(rate, from, to) else {
            return self.say(LoopStatus::Missed { why: "busy".into() });
        };
        let Some((_, st)) = self.state() else { return };
        if lock(&self.desk).generation() != generation {
            return self.say(LoopStatus::Missed { why: "reset".into() });
        }
        let first = alone(&st, into);
        let bpb = if first { self.settings.beats_per_bar } else { st.beats_per_bar };
        let mono = mono(&stereo);
        let end = (end - from) as usize;
        let Some(analysis) = repeat::analyse(&mono, rate, end, &self.search(bpb)) else {
            return self.say(LoopStatus::Missed { why: "silence".into() });
        };
        let Some(slot) = into.or_else(|| free_slot(&st)) else {
            return self.say(LoopStatus::Missed { why: "full".into() });
        };
        let choices = self.choices(rate, &analysis, end, first, bpb, &st);
        if into.is_none() {
            lock(&self.desk).name_new_part(slot, &st.slot_bars);
        }
        let edits = lock(&self.desk).slot_edits(slot);
        self.kept =
            Some(Kept { slot, stereo, from, end, analysis, first, choices, beats_per_bar: bpb, generation, edits });
        self.place_choice(rate, 0, false);
    }

    /// What the take may become: for the first loop the analysis decides the tempo, later ones are whole bars.
    fn choices(&self, rate: f32, a: &Analysis, end: usize, first: bool, bpb: u32, st: &LoopSnapshot) -> Vec<Choice> {
        if first && !self.settings.quantize {
            let len = if a.passes > 1 { a.best().len } else { end.saturating_sub(a.start) }.max(1);
            // As one bar a long take would fall below the slowest tempo the clock keeps: then as several.
            let one_bar = 60.0 * rate * bpb as f32 / len as f32;
            let bars = (BarClock::MIN_BPM / one_bar).ceil().max(1.0);
            return vec![Choice { len, bars: bars as u32, bpm: one_bar * bars }];
        }
        if first {
            return a.choices.clone();
        }
        let bar = BarClock::new(rate, st.bpm, st.beats_per_bar).samples_per_bar() as f32;
        let x = if a.passes > 1 { a.best().len } else { a.end.saturating_sub(a.start) } as f32 / bar;
        let near = x.round().max(1.0);
        let bars = if a.passes > 1 || (x - near).abs() <= SNAP_BARS {
            vec![near]
        } else {
            let (pad, cut) = (x.ceil(), x.floor().max(1.0));
            if x - cut <= pad - x { vec![cut, pad] } else { vec![pad, cut] }
        };
        bars.into_iter().map(|n| Choice { len: (n * bar) as usize, bars: n as u32, bpm: st.bpm }).collect()
    }

    fn choose(&mut self, bars: u32) {
        let Some((rate, _)) = self.state() else { return };
        let Some(i) = self.kept.as_ref().and_then(|k| k.choices.iter().position(|c| c.bars == bars)) else { return };
        self.place_choice(rate, i, true);
    }

    fn place_choice(&mut self, rate: f32, i: usize, adjust: bool) {
        let Some(k) = &self.kept else { return };
        let c = k.choices[i];
        let (start, len) = k.analysis.cut(&mono(&k.stereo), rate, &c, k.end);
        self.place(rate, c, start, len, adjust);
    }

    fn trim(&mut self, slot: usize, start: u32, end: u32) {
        if self.armed.is_some() {
            return;
        }
        let Some((rate, _)) = self.state() else { return };
        let Some(k) = self.kept.as_ref().filter(|k| k.slot == slot) else {
            let _ = lock(&self.desk).command(LoopCommand::TrimRecorded { slot, start, end });
            return;
        };
        let bpm = k.choices[0].bpm;
        let bar = BarClock::new(rate, bpm, k.beats_per_bar).samples_per_bar() as usize;
        let available = (k.end.saturating_sub(k.analysis.start)).div_ceil(bar).min(MAX_BARS as usize);
        if start >= end || end as usize > available {
            return;
        }
        let bars = end - start;
        let len = bars as usize * bar;
        let start = k.analysis.start + start as usize * bar;
        self.place(rate, Choice { len, bars, bpm }, start, len.min(k.end.saturating_sub(start)), true);
    }

    /// Plays the selected range while keeping the original audio for further adjustments; `adjust` for those.
    fn place(&mut self, rate: f32, c: Choice, start: usize, len: usize, adjust: bool) {
        let Some(k) = &mut self.kept else { return };
        let bpm = c.bpm;
        let bar = BarClock::new(rate, bpm, k.beats_per_bar).samples_per_bar() as usize;
        let frames = c.bars as usize * bar;
        let start_bar = (start.saturating_sub(k.analysis.start) + bar / 2) / bar;
        let available = k.end.saturating_sub(k.analysis.start).div_ceil(bar).min(MAX_BARS as usize);
        // A pass shorter than the bars ends early (a moment of silence), so the next attack is not in it twice;
        // the seam goes on from where the pass ended.
        let body = len.min(frames);
        let seam = seam_frames(rate) as usize;
        let mut audio = vec![0.0; 2 * (frames + seam)];
        copy_frames(&mut audio[..2 * body], &k.stereo, start);
        copy_frames(&mut audio[2 * frames..], &k.stereo, start + body);
        let place = LoopCommand::Place {
            slot: k.slot,
            audio: audio.into(),
            bars: c.bars,
            tempo: k.first.then_some((bpm, k.beats_per_bar)),
            anchor: k.from + start as u64,
            adjust,
        };
        let (slot, passes, generation) = (k.slot, k.analysis.passes, k.generation);
        let choices = k.choices.iter().map(|c| c.bars).collect();
        let mut desk = lock(&self.desk);
        if desk.generation() != generation || desk.slot_edits(slot) != k.edits {
            drop(desk);
            self.kept = None;
            return self.say(LoopStatus::Missed { why: "reset".into() });
        }
        if desk.command(place).is_ok() {
            k.edits = desk.slot_edits(slot);
            drop(desk);
            self.say(LoopStatus::Took {
                slot,
                bars: c.bars,
                bpm,
                passes,
                choices,
                start: start_bar as u32,
                available: available as u32,
            });
        }
    }
}

/// Fills `into` with `stereo` from frame `from` on; past its end `into` stays as it is.
fn copy_frames(into: &mut [f32], stereo: &[f32], from: usize) {
    let rest = stereo.get(2 * from..).unwrap_or_default();
    let n = rest.len().min(into.len());
    into[..n].copy_from_slice(&rest[..n]);
}

fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.as_chunks::<2>().0.iter().map(|[l, r]| 0.5 * (l + r)).collect()
}

/// Whether no slot but `into` holds a loop: then the take sets the tempo.
fn alone(st: &LoopSnapshot, into: Option<usize>) -> bool {
    st.slot_bars.iter().enumerate().all(|(i, &b)| b == 0 || Some(i) == into)
}

fn free_slot(st: &LoopSnapshot) -> Option<usize> {
    (0..SLOTS).find(|&s| st.slot_bars[s] == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loop may end after the last captured frame: its seam then starts past the end.
    #[test]
    fn copying_past_the_end_of_the_take_leaves_silence() {
        let stereo = [1.0, 2.0, 3.0, 4.0];
        for (from, want) in [(1, [3.0, 4.0, 0.0, 0.0]), (2, [0.0; 4]), (3, [0.0; 4])] {
            let mut into = [0.0; 4];
            copy_frames(&mut into, &stereo, from);
            assert_eq!(into, want, "from {from}");
        }
    }
}
