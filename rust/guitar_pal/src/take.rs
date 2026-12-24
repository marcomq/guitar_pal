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
use fx::stretch::stretch;
use mq_bridge::Publisher;
use serde::{Deserialize, Serialize};

use crate::engine::Guitar;
use crate::looper::{Desk, LoopAction, LoopStatus, TrimRange};

/// A length within this many bars of a whole bar count is that bar count.
const SNAP_BARS: f32 = 0.15;
const HEARING_EVERY: Duration = Duration::from_secs(2);
/// Live detection begins once this much is played: two passes of the shortest loop.
const HEARING_FROM_S: f32 = 3.0;
/// How long a capture may take to come back, and more per second of it: the ring is copied 300 times as fast as it plays.
const CAPTURE_WAIT: Duration = Duration::from_secs(3);
const CAPTURE_WAIT_PER_S: f32 = 0.05;
/// While listening, only this much is looked at: it is copied and analysed again every `HEARING_EVERY`.
const HEARING_S: f32 = 58.0;
/// A take begins no sooner than this after a click over the loudspeaker, so that it is not in the take.
const CLICK_HEARD_S: f32 = 0.15;
/// With the metronome, repeats are looked for this close to its tempo.
const CLICK_RANGE: f32 = 1.06;
/// `Job::Retime` keeps originals of up to this much together: 70 MB at 48 kHz.
const ORIGINALS_S: f32 = 180.0;
/// The looper takes the new loops in with its next callback.
const RETIME_WAIT: Duration = Duration::from_secs(1);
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
    /// All parts at this tempo.
    Retime(f32),
}

/// A loop as it was recorded, for the next `Job::Retime`: stretched only once, it sounds best.
struct Original {
    stereo: Box<[f32]>,
    bpm: f32,
    /// Of the loop made from it: with another one, the slot holds something else by now.
    revision: u64,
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
        let worker = Worker {
            desk,
            status,
            settings: TakeSettings::default(),
            armed: None,
            kept: None,
            originals: Default::default(),
        };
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
    originals: [Option<Original>; SLOTS],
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
                Ok(Job::Retime(bpm)) => {
                    if let Err(why) = self.retime(bpm) {
                        self.say(LoopStatus::Refused { slot: None, why: why.into() });
                    }
                    self.fit_originals();
                }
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
            None if self.settings.fallback => self.record_fallback(&st, into),
            None => {
                // Also when nothing plays: a loop may still be fading out, and the microphone would hear it.
                let _ = lock(&self.desk).send(LoopCommand::Stop);
                self.forget_take();
                let _ = lock(&self.desk).send(LoopCommand::Listening(true));
                let generation = lock(&self.desk).generation();
                let from = st.frame + (click_left_s(&st) * rate) as u64;
                self.armed = Some(Armed::Listening { from, heard_at: Instant::now(), into, generation });
                self.say(LoopStatus::Listening);
            }
            Some(Armed::Listening { from, into, generation, .. }) => {
                self.finish(rate, from, st.frame, into, generation);
                let _ = lock(&self.desk).send(LoopCommand::Listening(false));
            }
            Some(Armed::Recording { slot }) => {
                let _ = lock(&self.desk).send(LoopCommand::FinishTake { slot });
            }
        }
    }

    fn record_fallback(&mut self, st: &LoopSnapshot, into: Option<usize>) {
        let Some(slot) = into.or_else(|| free_slot(st)) else {
            return self.say(LoopStatus::Missed { why: "full".into() });
        };
        let mut desk = lock(&self.desk);
        let name = match into {
            Some(slot) => {
                let name = desk.slots().names()[slot].clone();
                let _ = desk.send(LoopCommand::Clear { slot });
                name
            }
            None => desk.name_new_part(slot, &st.slot_bars),
        };
        if alone(st, into) {
            let _ = desk.tempo(self.settings.bpm, self.settings.beats_per_bar);
        }
        if desk.act(LoopAction::Record, Some(&name)).is_ok() {
            drop(desk);
            self.armed = Some(Armed::Recording { slot });
            self.forget_take();
        }
    }

    fn forget_take(&mut self) {
        self.kept = None;
        lock(&self.desk).keep_take(None);
    }

    /// While listening: what the take holds so far, every few seconds.
    fn hear(&mut self) {
        let Some(Armed::Listening { from, heard_at, into, generation }) = self.armed else { return };
        let Some((rate, st)) = self.state() else { return };
        if heard_at.elapsed() < HEARING_EVERY || (st.frame.saturating_sub(from) as f32) < HEARING_FROM_S * rate {
            return;
        }
        self.armed = Some(Armed::Listening { from, heard_at: Instant::now(), into, generation });
        let search = self.search(&st, alone(&st, into));
        let from = from.max(st.frame.saturating_sub((HEARING_S * rate) as u64));
        let Some(stereo) = self.capture(rate, from, st.frame) else { return };
        let mono = mono(&stereo);
        if let Some(a) = repeat::analyse(&mono, rate, mono.len(), &search) {
            let c = a.best();
            self.say(LoopStatus::Hearing { bars: c.bars, passes: a.passes, bpm: c.bpm });
        }
    }

    /// The first loop is in the meter of the settings, later ones in that of the parts there are. With the
    /// metronome, the first one is in its meter and near its tempo.
    fn search(&self, st: &LoopSnapshot, first: bool) -> Search {
        let s = &self.settings;
        let clicked = first && self.to_the_click(st);
        let beats_per_bar = if first && !clicked { s.beats_per_bar } else { st.beats_per_bar };
        let (min_bpm, max_bpm) =
            if clicked { (st.bpm / CLICK_RANGE, st.bpm * CLICK_RANGE) } else { (s.min_bpm, s.max_bpm) };
        Search { beats_per_bar, min_bpm, max_bpm, repeats: s.repeats }
    }

    /// Whether the first loop is whole bars of the metronome.
    fn to_the_click(&self, st: &LoopSnapshot) -> bool {
        st.metronome && self.settings.quantize
    }

    /// The ring from frame `from` to `to`, stereo, once `to` is played.
    fn capture(&self, rate: f32, from: u64, to: u64) -> Option<Vec<f32>> {
        let frames = to.saturating_sub(from) as usize;
        if frames == 0 {
            return None;
        }
        lock(&self.desk).send(LoopCommand::Capture { from, into: vec![0.0; 2 * frames].into() }).ok()?;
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
        let search = self.search(&st, first);
        let bpb = search.beats_per_bar;
        let mono = mono(&stereo);
        let end = end.saturating_sub(from) as usize;
        let Some(analysis) = repeat::analyse(&mono, rate, end, &search) else {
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

    /// What the take may become: for the first loop the analysis decides the tempo, later ones are whole bars, and
    /// so is the first with the metronome, unless its repeats show that nobody played to it.
    fn choices(&self, rate: f32, a: &Analysis, end: usize, first: bool, bpb: u32, st: &LoopSnapshot) -> Vec<Choice> {
        if first && !self.settings.quantize {
            let len = if a.passes > 1 { a.best().len } else { end.saturating_sub(a.start) }.max(1);
            // As one bar a long take would fall below the slowest tempo the clock keeps: then as several.
            let one_bar = 60.0 * rate * bpb as f32 / len as f32;
            let bars = (BarClock::MIN_BPM / one_bar).ceil().max(1.0);
            return vec![Choice { len, bars: bars as u32, bpm: one_bar * bars }];
        }
        let bar = BarClock::new(rate, st.bpm, st.beats_per_bar).samples_per_bar() as f32;
        let x = if a.passes > 1 { a.best().len } else { a.end.saturating_sub(a.start) } as f32 / bar;
        let near = x.round().max(1.0);
        if first && (!self.to_the_click(st) || (a.passes > 1 && (x - near).abs() > SNAP_BARS)) {
            return a.choices.clone();
        }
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
        let whole_take = lock(&self.desk).kept_range(slot).is_some();
        let Some(k) = self.kept.as_ref().filter(|k| k.slot == slot && whole_take) else {
            let _ = lock(&self.desk).send(LoopCommand::TrimRecorded { slot, start, end });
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

    fn retime(&mut self, bpm: f32) -> Result<(), &'static str> {
        let (rate, state) = lock(&self.desk).attached().ok_or("busy")?;
        let revisions = std::array::from_fn(|s| state.slot_revision[s].load(Ordering::Relaxed));
        let st = state.snapshot();
        if self.armed.is_some() || st.running || st.fading || st.recording.is_some() {
            return Err("busy");
        }
        // The UI knows whole numbers: the one of a recorded tempo is that tempo.
        let mut recorded = (0..SLOTS).filter_map(|s| self.originals[s].as_ref().filter(|o| o.revision == revisions[s]));
        let bpm = recorded.find(|o| o.bpm.round() == bpm).map_or(bpm, |o| o.bpm);
        let clock = BarClock::new(rate, bpm, st.beats_per_bar);
        if alone(&st, None) || clock.bpm == st.bpm {
            return Ok(());
        }
        self.say(LoopStatus::Retiming);
        let seam = seam_frames(rate) as usize;
        let mut audio: [Option<Box<[f32]>>; SLOTS] = Default::default();
        for slot in (0..SLOTS).filter(|&s| st.slot_bars[s] > 0) {
            if self.originals[slot].as_ref().is_none_or(|o| o.revision != revisions[slot]) {
                self.originals[slot] = None;
                let (pcm, frames, revision) = Guitar::export(&self.desk, slot).map_err(|_| "busy")?;
                self.originals[slot] =
                    Some(Original { stereo: pcm[..2 * frames as usize].into(), bpm: st.bpm, revision });
            }
            let Some(o) = &self.originals[slot] else { return Err("busy") };
            if !(0.5..=2.0).contains(&(clock.bpm / o.bpm)) {
                return Err("range");
            }
            let frames = |c: BarClock| (st.slot_bars[slot] as u64 * c.samples_per_bar()) as usize;
            let recorded = frames(BarClock { bpm: o.bpm, ..clock });
            audio[slot] = Some(stretch(&o.stereo, recorded, frames(clock), seam, rate).into());
        }
        lock(&self.desk).send(LoopCommand::Retime { bpm: clock.bpm, audio, revisions }).map_err(|_| "busy")?;
        self.forget_take();
        let start = Instant::now();
        for (slot, original) in self.originals.iter_mut().enumerate() {
            let Some(o) = original.as_mut().filter(|_| st.slot_bars[slot] > 0) else {
                *original = None;
                continue;
            };
            let revision = revisions[slot] + 1;
            let done =
                || state.slot_revision[slot].load(Ordering::Relaxed) == revision && state.snapshot().bpm == clock.bpm;
            while !done() && start.elapsed() < RETIME_WAIT {
                std::thread::sleep(POLL);
            }
            // Refused, or edited again already: then this is not what the slot was made from.
            if done() {
                o.revision = revision;
            } else {
                *original = None;
            }
        }
        Ok(())
    }

    /// Forgets the originals that are too much together.
    fn fit_originals(&mut self) {
        let mut left = self.state().map_or(0, |(rate, _)| (ORIGINALS_S * rate) as usize);
        for original in &mut self.originals {
            let used = original.as_ref().map_or(0, |o| o.stereo.len() / 2);
            if used > left {
                *original = None;
            } else {
                left -= used;
            }
        }
    }

    /// Plays the selected range while keeping the original audio for further adjustments; `adjust` for those.
    fn place(&mut self, rate: f32, c: Choice, start: usize, len: usize, adjust: bool) {
        let Some(k) = &mut self.kept else { return };
        let bpm = c.bpm;
        let bar = BarClock::new(rate, bpm, k.beats_per_bar).samples_per_bar() as usize;
        let frames = c.bars as usize * bar;
        let start_bar = (start.saturating_sub(k.analysis.start) + bar / 2) / bar;
        let available = k.end.saturating_sub(k.analysis.start).div_ceil(bar).min(MAX_BARS as usize);
        let audio = pass(&k.stereo, start, len, frames, seam_frames(rate) as usize);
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
            self.forget_take();
            return self.say(LoopStatus::Missed { why: "reset".into() });
        }
        if desk.send(place).is_ok() {
            k.edits = desk.slot_edits(slot);
            let suggested = k.choices.first().map(|c| c.bars);
            let range = TrimRange { start: start_bar as u32, available: available as u32, suggested };
            desk.keep_take(Some((slot, range)));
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

/// The audio of one pass of `frames` from `start` on, plus the `seam` that runs on into the next pass. A cut `len`
/// clearly shorter than the pass fades out and leaves a moment of silence, so the next attack is not in it twice.
fn pass(stereo: &[f32], start: usize, len: usize, frames: usize, seam: usize) -> Vec<f32> {
    let mut audio = vec![0.0; 2 * (frames + seam)];
    let there = (stereo.len() / 2).saturating_sub(start);
    if len + seam >= frames && there >= frames + seam {
        copy_frames(&mut audio, stereo, start);
        return audio;
    }
    let body = len.min(frames).min(there);
    copy_frames(&mut audio[..2 * body], stereo, start);
    for (i, frame) in audio[..2 * body].rchunks_mut(2).take(seam).enumerate() {
        let gain = i as f32 / seam as f32;
        frame.iter_mut().for_each(|s| *s *= gain);
    }
    audio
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

/// How long the microphone may still hear the metronome's last click.
fn click_left_s(st: &LoopSnapshot) -> f32 {
    let since = st.beat_phase * 60.0 / st.bpm;
    if st.metronome { (CLICK_HEARD_S - since).max(0.0) } else { 0.0 }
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

    /// What the ear gets at the joint: the pass, then the seam faded into the start of the next one.
    fn steps(audio: &[f32], frames: usize, seam: usize) -> f32 {
        let at = |i: usize| audio[2 * i];
        let next = (0..seam).map(|i| {
            let x = i as f32 / seam as f32;
            at(i) * x + at(frames + i) * (1.0 - x)
        });
        let heard: Vec<f32> = (0..frames).map(at).chain(next).collect();
        heard.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn the_joint_has_no_step_when_the_cut_is_shorter_than_the_bars() {
        let (frames, seam) = (4800, 240);
        let level = vec![0.5; 2 * 10_000];
        for (start, len) in [(0, frames), (0, frames - 4), (0, frames - 1000), (6000, 4000), (5100, frames)] {
            let audio = pass(&level, start, len, frames, seam);
            assert_eq!(audio.len(), 2 * (frames + seam));
            assert!(steps(&audio, frames, seam) < 0.01, "start {start}, len {len}");
        }
    }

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
