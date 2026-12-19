//! A looper with named parts: up to `SLOTS` loops of whole bars (verse, chorus, ...), one playing at a time,
//! switched on bar lines. Names live on the control side; here a slot is an index.
//!
//! ```text
//!   input ──► ring (last 30 s, always) ──copy [start + offset, end + seam)──► slot buffer
//!   slot buffer ──► voice (one playing, one fading out) ──► + output     metronome clicks ──► + output
//! ```
//!
//! A take is a span of the ring between two bar lines, so it can start where it should have started, even
//! when the command came late. `offset` moves the span later by the round trip of the audio, so what was
//! played on the beat lands on the beat. The slot keeps a `seam` of input past its end: the next pass
//! crossfades out of it into its start, so the loop has no click.
//!
//! `process` runs on the audio thread: it never allocates, locks or frees. Slot buffers come in with
//! `LoopCommand::Record` and `Load` and go back through `Sink::free`; `Export` copies a loop out, a little
//! each callback, into a buffer it then hands to `Sink::exported`.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32};

use crate::clock::BarClock;
use crate::params::Param;

pub const SLOTS: usize = 8;
pub const MAX_BARS: u64 = 32;
/// Upper bound for one slot, whatever the tempo: 60 s of stereo are 23 MB at 48 kHz.
pub const MAX_SLOT_S: f32 = 60.0;
const RING_S: f32 = 30.0;
const SEAM_S: f32 = 0.005;
/// The first pass of a voice fades in this fast, against a click when the take starts mid-wave.
const ENTRY_S: f32 = 0.001;
const CLICK_S: f32 = 0.03;
const CLICK_GAIN: f32 = 0.25;
/// Audio an export copies per callback: 0.2 MB at 48 kHz, so a 30 s loop is out in 60 callbacks.
const EXPORT_S: f32 = 0.5;

/// When a queued slot takes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    NextBar,
    /// When the loop that plays now comes round to its start.
    LoopEnd,
}

#[derive(Debug)]
pub enum LoopCommand {
    /// Only while stopped and with all slots empty: the loops are cut to the grid.
    Tempo {
        bpm: f32,
        beats_per_bar: u32,
    },
    /// Records into `slot` from the next bar line (after a bar of count-in when stopped) until the next
    /// `Record`, `Play` or `Stop`, or until the buffer is full. `buffer` from `slot_buffer`; the old one is freed.
    /// Recording the slot that records now ends it.
    Record {
        slot: usize,
        buffer: Box<[f32]>,
    },
    /// Plays `slot` endlessly: at once when stopped, else at the `switch`. Its own slot again cancels a queued switch.
    Play {
        slot: usize,
        switch: Switch,
    },
    /// At the next bar line; a count-in is cancelled at once.
    Stop,
    Clear {
        slot: usize,
    },
    /// Copies the loop in `slot`, its seam included, into `into` and hands both to `Sink::exported`.
    /// One at a time; refused while the slot is empty or records.
    Export {
        slot: usize,
        into: Box<[f32]>,
    },
    /// Puts a loop of `bars` bars at this tempo into `slot`, e.g. from a file: stereo, its seam after it.
    /// Refused while the slot plays or records.
    Load {
        slot: usize,
        audio: Box<[f32]>,
        bars: u32,
    },
    Metronome(bool),
    /// Stops at once and empties every slot.
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing recorded in the slot.
    Empty,
    /// Over the loudspeaker, recording and playing at once would record the loop again; or the slot is in use.
    Busy,
    /// The tempo changes only while stopped and with all slots empty.
    Tempo,
    /// No such slot.
    Slot,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LoopEvent {
    CountIn { slot: usize },
    Recording { slot: usize },
    Recorded { slot: usize, bars: u32 },
    Playing { slot: usize },
    Queued { slot: usize },
    Stopped,
    Cleared { slot: usize },
    Loaded { slot: usize, bars: u32 },
    Tempo { bpm: f32, beats_per_bar: u32 },
    Refused { slot: Option<usize>, why: Refusal },
}

/// Where the looper's reports and spent buffers go: rings to other threads, in the app.
pub trait Sink {
    fn event(&mut self, e: LoopEvent);
    fn free(&mut self, buffer: Box<[f32]>);
    /// The first `frames` of `audio` hold the loop of `slot`, from `LoopCommand::Export`.
    fn exported(&mut self, slot: usize, audio: Box<[f32]>, frames: u64) {
        let _ = (slot, frames);
        self.free(audio);
    }
}

/// What the UI shows, written by `Looper::process` once per callback. Slots are -1 for none.
pub struct LoopState {
    pub running: AtomicBool,
    pub counting_in: AtomicBool,
    pub recording: AtomicI32,
    pub playing: AtomicI32,
    pub queued: AtomicI32,
    /// Bar within the playing loop, or since the take began.
    pub bar: AtomicU32,
    /// Length of the playing loop; 0 while only recording.
    pub bars: AtomicU32,
    pub beat: AtomicU32,
    pub beat_phase: Param,
    /// Beats until the queued slot takes over, -1 for none.
    pub switch_in_beats: AtomicI32,
    pub bpm: Param,
    pub beats_per_bar: AtomicU32,
    pub metronome: AtomicBool,
    /// Bars recorded in each slot, 0 = empty.
    pub slot_bars: [AtomicU32; SLOTS],
}

/// A plain copy of `LoopState`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LoopSnapshot {
    pub running: bool,
    pub counting_in: bool,
    pub recording: Option<usize>,
    pub playing: Option<usize>,
    pub queued: Option<usize>,
    pub bar: u32,
    pub bars: u32,
    pub beat: u32,
    pub beat_phase: f32,
    pub switch_in_beats: Option<u32>,
    pub bpm: f32,
    pub beats_per_bar: u32,
    pub metronome: bool,
    pub slot_bars: [u32; SLOTS],
}

impl Default for LoopState {
    fn default() -> Self {
        Self {
            running: AtomicBool::new(false),
            counting_in: AtomicBool::new(false),
            recording: AtomicI32::new(-1),
            playing: AtomicI32::new(-1),
            queued: AtomicI32::new(-1),
            bar: AtomicU32::new(0),
            bars: AtomicU32::new(0),
            beat: AtomicU32::new(0),
            beat_phase: Param::new(0.0),
            switch_in_beats: AtomicI32::new(-1),
            bpm: Param::new(120.0),
            beats_per_bar: AtomicU32::new(4),
            metronome: AtomicBool::new(false),
            slot_bars: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }
}

impl LoopState {
    pub fn snapshot(&self) -> LoopSnapshot {
        let slot = |a: &AtomicI32| usize::try_from(a.load(Relaxed)).ok();
        LoopSnapshot {
            running: self.running.load(Relaxed),
            counting_in: self.counting_in.load(Relaxed),
            recording: slot(&self.recording),
            playing: slot(&self.playing),
            queued: slot(&self.queued),
            bar: self.bar.load(Relaxed),
            bars: self.bars.load(Relaxed),
            beat: self.beat.load(Relaxed),
            beat_phase: self.beat_phase.get(),
            switch_in_beats: u32::try_from(self.switch_in_beats.load(Relaxed)).ok(),
            bpm: self.bpm.get(),
            beats_per_bar: self.beats_per_bar.load(Relaxed),
            metronome: self.metronome.load(Relaxed),
            slot_bars: std::array::from_fn(|i| self.slot_bars[i].load(Relaxed)),
        }
    }
}

/// A buffer for one slot at this tempo: `MAX_BARS` bars or `MAX_SLOT_S`, whichever is shorter, plus the seam.
/// Allocate it off the audio thread.
pub fn slot_buffer(rate: f32, bpm: f32, beats_per_bar: u32) -> Box<[f32]> {
    vec![0.0; 2 * capacity_frames(&BarClock::new(rate, bpm, beats_per_bar)) as usize].into_boxed_slice()
}

fn capacity_frames(clock: &BarClock) -> u64 {
    let bar = clock.samples_per_bar();
    let bars = MAX_BARS.min((MAX_SLOT_S * clock.rate) as u64 / bar).max(1);
    bars * bar + seam_frames(clock.rate)
}

fn seam_frames(rate: f32) -> u64 {
    (SEAM_S * rate) as u64
}

#[derive(Default)]
struct Slot {
    buffer: Option<Box<[f32]>>,
    /// Loop length in frames; 0 while empty or recording.
    len: u64,
    /// Frames of the buffer already copied from the ring.
    copied: u64,
}

/// A span of the ring on its way into a slot. All positions are on the looper's own frame count.
#[derive(Clone, Copy)]
struct Take {
    slot: usize,
    start: u64,
    /// Set by the command that ends it; until then, the end of the buffer.
    end: Option<u64>,
    limit: u64,
    offset: u64,
    /// A loop played on (headphones) while it was recorded: it goes on playing afterwards.
    keep_playing: bool,
}

impl Take {
    fn end(&self) -> u64 {
        self.end.unwrap_or(self.limit)
    }
}

/// A loop on its way out: `done` of its `frames` copied into `into`.
struct Export {
    slot: usize,
    into: Box<[f32]>,
    frames: u64,
    done: u64,
}

#[derive(Clone, Copy)]
struct Voice {
    slot: usize,
    start: u64,
    /// When it is first heard: later than `start` when it took over on a bar line that was past.
    entered: u64,
}

pub struct Looper {
    rate: f32,
    clock: BarClock,
    /// Frames processed so far: the time line of everything here.
    now: u64,
    /// The frame of bar 0 while running.
    origin: Option<u64>,
    ring: Box<[f32]>,
    slots: [Slot; SLOTS],
    take: Option<Take>,
    /// The take before, ended, while the rest of it is copied.
    finishing: Option<Take>,
    voice: Option<Voice>,
    fading: Option<(Voice, u64)>,
    queued: Option<(usize, u64)>,
    stop_at: Option<u64>,
    count_in_until: u64,
    metronome: bool,
    next_click: u64,
    click_beat: u64,
    click: (u64, f32),
    offset: u64,
    speaker: bool,
    export: Option<Export>,
    state: Arc<LoopState>,
}

impl Looper {
    /// Allocates the ring: 30 s of stereo, 11.5 MB at 48 kHz.
    pub fn new(rate: f32) -> Self {
        let ring_frames = (RING_S * rate) as usize;
        Self {
            rate,
            clock: BarClock::new(rate, 120.0, 4),
            now: 0,
            origin: None,
            ring: vec![0.0; 2 * ring_frames].into_boxed_slice(),
            slots: Default::default(),
            take: None,
            finishing: None,
            voice: None,
            fading: None,
            queued: None,
            stop_at: None,
            count_in_until: 0,
            metronome: false,
            next_click: 0,
            click_beat: 0,
            click: (0, 0.0),
            offset: 0,
            speaker: false,
            export: None,
            state: Arc::new(LoopState::default()),
        }
    }

    pub fn state(&self) -> Arc<LoopState> {
        self.state.clone()
    }

    /// How much later than the grid the input arrives: the round trip output → ears → guitar → microphone.
    pub fn set_offset_ms(&mut self, ms: f32) {
        self.offset = (ms.max(0.0) * self.rate / 1000.0) as u64;
    }

    /// Over the loudspeaker the microphone hears the loop: then nothing is recorded while one plays.
    pub fn set_speaker(&mut self, on: bool) {
        self.speaker = on;
    }

    fn ring_frames(&self) -> u64 {
        (self.ring.len() / 2) as u64
    }

    fn seam(&self) -> u64 {
        seam_frames(self.rate)
    }

    fn next_bar(&self) -> u64 {
        match self.origin {
            Some(o) => o + self.clock.next_bar_at(self.now - o),
            None => self.now,
        }
    }

    /// The bar line nearest to `late` frames ago, never inside the count-in; without a grid, now.
    fn bar_line(&self, late: u64) -> u64 {
        let Some(o) = self.origin else { return self.now };
        if late == 0 {
            return self.next_bar();
        }
        let said = self.now.saturating_sub(late).max(o).max(self.count_in_until) - o;
        let bar = self.clock.samples_per_bar();
        o + (said + bar / 2) / bar * bar
    }

    fn start_transport(&mut self) {
        self.origin = Some(self.now);
        self.click_beat = 0;
        self.next_click = self.now;
    }

    pub fn command(&mut self, cmd: LoopCommand, sink: &mut impl Sink) {
        self.command_late(cmd, 0, sink);
    }

    /// As `command`, for one meant `late` frames ago, e.g. spoken: `Record`, `Play` and `Stop` then take the bar
    /// line nearest to when it was meant, even one that is past. The ring still holds what was played since.
    pub fn command_late(&mut self, cmd: LoopCommand, late: u64, sink: &mut impl Sink) {
        match cmd {
            LoopCommand::Tempo { bpm, beats_per_bar } => {
                if self.origin.is_some() || self.slots.iter().any(|s| s.buffer.is_some()) {
                    return sink.event(LoopEvent::Refused { slot: None, why: Refusal::Tempo });
                }
                self.clock = BarClock::new(self.rate, bpm, beats_per_bar);
                sink.event(LoopEvent::Tempo { bpm: self.clock.bpm, beats_per_bar: self.clock.beats_per_bar });
            }
            LoopCommand::Record { slot, buffer } => self.record(slot, buffer, late, sink),
            LoopCommand::Play { slot, switch } => self.play(slot, switch, late, sink),
            LoopCommand::Stop => self.stop(late, sink),
            LoopCommand::Clear { slot } => {
                if slot >= SLOTS {
                    return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Slot });
                }
                let busy = |v: Option<Voice>| v.is_some_and(|v| v.slot == slot);
                if busy(self.voice) || self.taking(slot) {
                    return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Busy });
                }
                if self.fading.is_some_and(|(v, _)| v.slot == slot) {
                    self.fading = None;
                }
                if self.queued.is_some_and(|(s, _)| s == slot) {
                    self.queued = None;
                }
                if let Some(b) = std::mem::take(&mut self.slots[slot]).buffer {
                    sink.free(b);
                    sink.event(LoopEvent::Cleared { slot });
                }
            }
            LoopCommand::Export { slot, into } => self.export(slot, into, sink),
            LoopCommand::Load { slot, audio, bars } => self.load(slot, audio, bars, sink),
            LoopCommand::Metronome(on) => self.metronome = on,
            LoopCommand::Reset => {
                if let Some(e) = self.export.take() {
                    sink.free(e.into);
                }
                self.origin = None;
                (self.take, self.finishing, self.voice, self.fading, self.queued, self.stop_at) =
                    (None, None, None, None, None, None);
                self.count_in_until = 0;
                for (slot, s) in self.slots.iter_mut().enumerate() {
                    if let Some(b) = std::mem::take(s).buffer {
                        sink.free(b);
                        sink.event(LoopEvent::Cleared { slot });
                    }
                }
                sink.event(LoopEvent::Stopped);
            }
        }
    }

    /// Whether `slot` is being recorded or copied out.
    fn taking(&self, slot: usize) -> bool {
        [self.take, self.finishing].iter().flatten().any(|t| t.slot == slot)
            || self.export.as_ref().is_some_and(|e| e.slot == slot)
    }

    fn export(&mut self, slot: usize, into: Box<[f32]>, sink: &mut impl Sink) {
        let why = match self.slots.get(slot) {
            None => Some(Refusal::Slot),
            Some(s) if s.len == 0 => Some(Refusal::Empty),
            Some(_) if self.export.is_some() || self.taking(slot) => Some(Refusal::Busy),
            Some(s) if ((into.len() / 2) as u64) < s.len => Some(Refusal::Slot),
            Some(_) => None,
        };
        if let Some(why) = why {
            sink.event(LoopEvent::Refused { slot: Some(slot), why });
            return sink.free(into);
        }
        let s = &self.slots[slot];
        let frames = (s.len + self.seam()).min(s.copied).min((into.len() / 2) as u64);
        self.export = Some(Export { slot, into, frames, done: 0 });
    }

    /// Copies the next piece of the export; hands it over once complete.
    fn export_step(&mut self, sink: &mut impl Sink) {
        let Some(e) = &mut self.export else { return };
        let Some(buf) = &self.slots[e.slot].buffer else { return };
        let n = ((EXPORT_S * self.rate) as u64).max(1).min(e.frames - e.done);
        let (a, b) = (2 * e.done as usize, 2 * (e.done + n) as usize);
        e.into[a..b].copy_from_slice(&buf[a..b]);
        e.done += n;
        if e.done == e.frames
            && let Some(e) = self.export.take()
        {
            sink.exported(e.slot, e.into, e.frames);
        }
    }

    fn load(&mut self, slot: usize, audio: Box<[f32]>, bars: u32, sink: &mut impl Sink) {
        let frames = bars as u64 * self.clock.samples_per_bar();
        let why = if slot >= SLOTS || bars == 0 || ((audio.len() / 2) as u64) < frames {
            Some(Refusal::Slot)
        } else if [self.voice, self.fading.map(|f| f.0)].iter().flatten().any(|v| v.slot == slot) || self.taking(slot) {
            Some(Refusal::Busy)
        } else {
            None
        };
        if let Some(why) = why {
            sink.event(LoopEvent::Refused { slot: Some(slot), why });
            return sink.free(audio);
        }
        let copied = (audio.len() / 2) as u64;
        if let Some(old) = self.slots[slot].buffer.replace(audio) {
            sink.free(old);
        }
        self.slots[slot].len = frames;
        self.slots[slot].copied = copied;
        sink.event(LoopEvent::Loaded { slot, bars });
    }

    /// Where a take ends that should end at `at`: on a bar line, at least one bar long, within its buffer.
    fn end_of(&self, t: &Take, at: u64) -> u64 {
        at.max(t.start + self.clock.samples_per_bar()).min(t.limit)
    }

    fn record(&mut self, slot: usize, buffer: Box<[f32]>, late: u64, sink: &mut impl Sink) {
        fn refuse(sink: &mut impl Sink, slot: usize, why: Refusal, buffer: Box<[f32]>) {
            sink.event(LoopEvent::Refused { slot: Some(slot), why });
            sink.free(buffer);
        }
        if slot >= SLOTS {
            return refuse(sink, slot, Refusal::Slot, buffer);
        }
        if let Some(t) = self.take.filter(|t| t.slot == slot) {
            if t.end.is_none() {
                let end = self.end_of(&t, self.bar_line(late));
                self.take = Some(Take { end: Some(end), ..t });
                if end < self.now {
                    self.take = None;
                    self.end_past(Take { end: Some(end), ..t }, true, sink);
                }
            }
            return sink.free(buffer);
        }
        let bar = self.clock.samples_per_bar();
        let bars = ((buffer.len() / 2) as u64).saturating_sub(self.seam()) / bar;
        if bars == 0 {
            return refuse(sink, slot, Refusal::Slot, buffer);
        }
        let playing = self.voice.is_some_and(|v| v.slot == slot) || self.fading.is_some_and(|(v, _)| v.slot == slot);
        let exporting = self.export.as_ref().is_some_and(|e| e.slot == slot);
        if playing || exporting || self.finishing.is_some_and(|t| t.slot == slot) || (self.speaker && self.voice.is_some())
        {
            return refuse(sink, slot, Refusal::Busy, buffer);
        }
        let start = if self.origin.is_none() {
            self.start_transport();
            self.count_in_until = self.now + bar;
            sink.event(LoopEvent::CountIn { slot });
            self.count_in_until
        } else {
            self.bar_line(late)
        };
        // Record over another take: that one ends where this one begins.
        if let Some(t) = self.take.take() {
            let t = Take { end: Some(self.end_of(&t, t.end().min(start))), ..t };
            if t.end() < self.now { self.end_past(t, false, sink) } else { self.finish(t) }
        }
        if self.queued.is_some_and(|(s, _)| s == slot) {
            self.queued = None;
        }
        if let Some(old) = self.slots[slot].buffer.replace(buffer) {
            sink.free(old);
        }
        self.slots[slot].len = 0;
        self.slots[slot].copied = 0;
        let keep_playing = self.voice.is_some();
        let take = Take { slot, start, end: None, limit: start + bars * bar, offset: self.offset, keep_playing };
        self.take = Some(take);
        if start < self.now {
            self.began(take, sink);
        }
    }

    /// A take ended on a bar line that is past: what `on_bar_line` would have done there, at once.
    fn end_past(&mut self, t: Take, switch: bool, sink: &mut impl Sink) {
        self.finish(t);
        self.copy(t, self.now);
        self.recorded(t, switch, sink);
    }

    fn recorded(&mut self, t: Take, switch: bool, sink: &mut impl Sink) {
        let len = t.end() - t.start;
        self.slots[t.slot].len = len;
        sink.event(LoopEvent::Recorded { slot: t.slot, bars: (len / self.clock.samples_per_bar()) as u32 });
        if switch && !t.keep_playing {
            self.switch_to(t.slot, t.end(), sink);
        }
    }

    fn began(&mut self, t: Take, sink: &mut impl Sink) {
        sink.event(LoopEvent::Recording { slot: t.slot });
        if !t.keep_playing {
            self.fade_out();
        }
    }

    /// Moves an ended take to `finishing`; one still finishing there gets what the ring holds by now.
    fn finish(&mut self, t: Take) {
        if let Some(old) = self.finishing.take() {
            self.copy(old, u64::MAX);
        }
        self.finishing = Some(t);
    }

    fn play(&mut self, slot: usize, switch: Switch, late: u64, sink: &mut impl Sink) {
        if slot >= SLOTS {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Slot });
        }
        if self.slots[slot].len == 0 {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Empty });
        }
        if self.speaker && self.take.is_some() {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Busy });
        }
        if self.voice.is_some_and(|v| v.slot == slot) && self.stop_at.is_none() {
            self.queued = None;
            return;
        }
        let Some(_) = self.origin else {
            self.start_transport();
            self.voice = Some(Voice { slot, start: self.now, entered: self.now });
            return sink.event(LoopEvent::Playing { slot });
        };
        let at = match (switch, self.voice) {
            (Switch::LoopEnd, Some(v)) => {
                let len = self.slots[v.slot].len.max(1);
                v.start + (self.now - v.start).div_ceil(len) * len
            }
            _ => self.bar_line(late),
        };
        self.stop_at = None;
        if at < self.now {
            self.queued = None;
            return self.switch_to(slot, at, sink);
        }
        self.queued = Some((slot, at));
        sink.event(LoopEvent::Queued { slot });
    }

    fn stop(&mut self, late: u64, sink: &mut impl Sink) {
        if self.origin.is_none() {
            return;
        }
        if self.count_in_until > self.now
            && let Some(t) = self.take.take()
        {
            self.origin = None;
            self.count_in_until = 0;
            if let Some(b) = self.slots[t.slot].buffer.take() {
                sink.free(b);
            }
            self.slots[t.slot] = Slot::default();
            return sink.event(LoopEvent::Stopped);
        }
        let at = self.bar_line(late);
        self.stop_at = Some(at.max(self.now));
        if let Some(t) = self.take {
            let t = Take { end: Some(self.end_of(&t, t.end().min(at))), ..t };
            self.stop_at = Some(t.end().max(self.now));
            self.take = Some(t);
            if t.end() < self.now {
                self.take = None;
                self.end_past(t, false, sink);
            }
        }
        self.queued = None;
    }

    /// Records `left`/`right` and adds the loop and the clicks to them, in place.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], sink: &mut impl Sink) {
        let ring_frames = self.ring_frames();
        let entry = ((ENTRY_S * self.rate) as u64).max(1);
        let seam = self.seam();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let at = 2 * (self.now % ring_frames) as usize;
            self.ring[at] = *l;
            self.ring[at + 1] = *r;
            if self.origin.is_some() {
                self.on_bar_line(sink);
            }
            let (mut pl, mut pr) = (0.0, 0.0);
            if let Some(v) = self.voice {
                let (a, b) = self.voice_frame(v, entry, seam);
                pl += a;
                pr += b;
            }
            if let Some((v, left)) = self.fading {
                let g = left as f32 / seam.max(1) as f32;
                let (a, b) = self.voice_frame(v, entry, seam);
                pl += a * g;
                pr += b * g;
                self.fading = (left > 1).then_some((v, left - 1));
            }
            let c = self.click_sample();
            *l += pl + c;
            *r += pr + c;
            self.now += 1;
        }
        if let Some(t) = self.finishing
            && self.copy(t, self.now)
        {
            self.finishing = None;
        }
        if let Some(t) = self.take {
            self.copy(t, self.now);
        }
        self.export_step(sink);
        self.publish();
    }

    /// What happens on this frame: takes begin and end, slots take over, the transport stops.
    fn on_bar_line(&mut self, sink: &mut impl Sink) {
        let now = self.now;
        let new_take = self.take.is_some_and(|t| t.start == now);
        if let Some(t) = self.take.filter(|t| t.end() == now) {
            self.take = None;
            self.finish(t);
        }
        if let Some(t) = self.finishing.filter(|t| t.end() == now) {
            self.recorded(t, self.stop_at != Some(now) && !new_take, sink);
        }
        if let Some(t) = self.take.filter(|t| t.start == now) {
            self.began(t, sink);
        }
        if let Some((slot, at)) = self.queued
            && at == now
        {
            self.queued = None;
            if self.slots[slot].len > 0 {
                self.switch_to(slot, now, sink);
            } else {
                sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Empty });
            }
        }
        if self.stop_at == Some(now) {
            self.stop_at = None;
            self.origin = None;
            self.fade_out();
            sink.event(LoopEvent::Stopped);
        }
    }

    /// `slot` plays as if it had begun at `start`: a past one enters it mid-way.
    fn switch_to(&mut self, slot: usize, start: u64, sink: &mut impl Sink) {
        self.fade_out();
        self.voice = Some(Voice { slot, start, entered: self.now });
        sink.event(LoopEvent::Playing { slot });
    }

    fn fade_out(&mut self) {
        if let Some(v) = self.voice.take() {
            self.fading = Some((v, self.seam().max(1)));
        }
    }

    fn voice_frame(&self, v: Voice, entry: u64, seam: u64) -> (f32, f32) {
        Self::frame_of(&self.slots, v, self.now, entry, seam)
    }

    fn frame_of(slots: &[Slot; SLOTS], v: Voice, now: u64, entry: u64, seam: u64) -> (f32, f32) {
        let s = &slots[v.slot];
        let Some(buf) = &s.buffer else { return (0.0, 0.0) };
        if s.len == 0 || now < v.start {
            return (0.0, 0.0);
        }
        let t = now - v.start;
        let (pass, i) = (t / s.len, t % s.len);
        let at = |f: u64| {
            let k = 2 * f as usize;
            if f < s.copied && k + 1 < buf.len() { (buf[k], buf[k + 1]) } else { (0.0, 0.0) }
        };
        let (a, b) = at(i);
        let g = ((now - v.entered.min(now)) as f32 / entry as f32).min(1.0);
        if pass > 0 && i < seam && s.copied >= s.len + seam {
            let x = i as f32 / seam as f32;
            let (ta, tb) = at(s.len + i);
            return ((a * x + ta * (1.0 - x)) * g, (b * x + tb * (1.0 - x)) * g);
        }
        (a * g, b * g)
    }

    /// Copies what the ring holds of `t` up to frame `upto` into its slot; `true` once all of it is there.
    fn copy(&mut self, t: Take, upto: u64) -> bool {
        let ring_frames = self.ring_frames();
        let total = t.end.map_or(t.limit, |e| e + self.seam()) - t.start;
        let s = &mut self.slots[t.slot];
        let Some(buf) = &mut s.buffer else { return true };
        let total = total.min((buf.len() / 2) as u64);
        let available = upto.min(self.now).saturating_sub(t.start + t.offset).min(total);
        while s.copied < available {
            let src = t.start + t.offset + s.copied;
            if self.now - src <= ring_frames {
                let (k, r) = (2 * s.copied as usize, 2 * (src % ring_frames) as usize);
                buf[k] = self.ring[r];
                buf[k + 1] = self.ring[r + 1];
            }
            s.copied += 1;
        }
        t.end.is_some() && s.copied >= total
    }

    fn click_sample(&mut self) -> f32 {
        let Some(origin) = self.origin else { return 0.0 };
        if self.now == self.next_click {
            if self.metronome || self.now < self.count_in_until {
                let downbeat = self.click_beat.is_multiple_of(self.clock.beats_per_bar as u64);
                self.click = (self.now, if downbeat { 1600.0 } else { 1000.0 });
            }
            self.click_beat += 1;
            self.next_click = origin + self.clock.beat_at(self.click_beat);
        }
        let (since, freq) = self.click;
        let t = (self.now - since) as f32 / self.rate;
        if freq == 0.0 || t >= CLICK_S {
            return 0.0;
        }
        CLICK_GAIN * (1.0 - t / CLICK_S).powi(2) * (std::f32::consts::TAU * freq * t).sin()
    }

    fn publish(&self) {
        let st = &self.state;
        let slot = |s: Option<usize>| s.map_or(-1, |s| s as i32);
        let bar = self.clock.samples_per_bar();
        st.running.store(self.origin.is_some(), Relaxed);
        st.counting_in.store(self.origin.is_some() && self.now < self.count_in_until, Relaxed);
        let recording = self.take.filter(|t| t.start <= self.now).or(self.finishing.filter(|t| t.end() > self.now));
        st.recording.store(slot(recording.map(|t| t.slot)), Relaxed);
        st.playing.store(slot(self.voice.map(|v| v.slot)), Relaxed);
        st.queued.store(slot(self.queued.map(|q| q.0)), Relaxed);
        let (bar_in, bars) = match (self.voice, recording) {
            (Some(v), _) if self.slots[v.slot].len > 0 => {
                let len = self.slots[v.slot].len;
                (((self.now - v.start) % len) / bar, len / bar)
            }
            (_, Some(t)) => ((self.now - t.start) / bar, 0),
            _ => (0, 0),
        };
        st.bar.store(bar_in as u32, Relaxed);
        st.bars.store(bars as u32, Relaxed);
        let p = self.origin.map(|o| self.clock.position(self.now - o));
        st.beat.store(p.map_or(0, |p| p.beat), Relaxed);
        st.beat_phase.set(p.map_or(0.0, |p| p.phase));
        let beat_len = self.clock.samples_per_beat();
        let switch_in = self.queued.map_or(-1, |(_, at)| ((at - self.now.min(at)) as f64 / beat_len).floor() as i32);
        st.switch_in_beats.store(switch_in, Relaxed);
        st.bpm.set(self.clock.bpm);
        st.beats_per_bar.store(self.clock.beats_per_bar, Relaxed);
        st.metronome.store(self.metronome, Relaxed);
        for (i, s) in self.slots.iter().enumerate() {
            st.slot_bars[i].store((s.len / bar) as u32, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 8_000.0;
    /// 120 BPM in 4/4 at 8 kHz: 16 000 frames a bar.
    const BAR: usize = 16_000;

    #[derive(Default)]
    struct Collect {
        events: Vec<(u64, LoopEvent)>,
        freed: usize,
        now: u64,
        exported: Option<(usize, Box<[f32]>, u64)>,
    }

    impl Sink for Collect {
        fn event(&mut self, e: LoopEvent) {
            self.events.push((self.now, e));
        }
        fn free(&mut self, _: Box<[f32]>) {
            self.freed += 1;
        }
        fn exported(&mut self, slot: usize, audio: Box<[f32]>, frames: u64) {
            self.exported = Some((slot, audio, frames));
        }
    }

    fn looper() -> (Looper, Collect) {
        let mut l = Looper::new(RATE);
        let mut c = Collect::default();
        l.command(LoopCommand::Tempo { bpm: 120.0, beats_per_bar: 4 }, &mut c);
        (l, c)
    }

    fn buffer() -> Box<[f32]> {
        slot_buffer(RATE, 120.0, 4)
    }

    /// Feeds `frames` of `input(frame)` one frame at a time, so every event carries its exact frame.
    fn run(l: &mut Looper, c: &mut Collect, frames: usize, input: impl Fn(u64) -> f32) -> Vec<f32> {
        run_in(l, c, frames, 1, input)
    }

    fn run_in(l: &mut Looper, c: &mut Collect, frames: usize, block: usize, input: impl Fn(u64) -> f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames);
        let mut done = 0;
        while done < frames {
            let n = block.min(frames - done);
            let mut left: Vec<f32> = (0..n).map(|i| input(l.now + i as u64)).collect();
            let mut right = left.clone();
            c.now = l.now;
            l.process(&mut left, &mut right, c);
            out.extend(left);
            done += n;
        }
        c.now = l.now;
        out
    }

    fn ramp(f: u64) -> f32 {
        (f % 1000) as f32 / 1000.0
    }

    fn events(c: &Collect) -> Vec<LoopEvent> {
        c.events.iter().map(|e| e.1).collect()
    }

    #[test]
    fn four_bars_after_a_count_in_play_back_exactly() {
        let (mut l, mut c) = looper();
        l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
        run_in(&mut l, &mut c, 4 * BAR + 1, 256, ramp);
        assert!(events(&c).contains(&LoopEvent::Recording { slot: 1 }));
        l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
        run_in(&mut l, &mut c, BAR - 1, 256, ramp);

        // Silence in from here: what comes out is the take, which began after a bar of count-in.
        let out = run_in(&mut l, &mut c, 8 * BAR, 256, |_| 0.0);
        assert!(events(&c).contains(&LoopEvent::Recorded { slot: 1, bars: 4 }), "{:?}", events(&c));
        assert_eq!(c.freed, 1);
        let take_start = BAR as u64;
        let entry = (ENTRY_S * RATE) as usize;
        let seam = (SEAM_S * RATE) as usize;
        for (k, &v) in out.iter().enumerate() {
            let i = k % (4 * BAR);
            let skip = if k < 4 * BAR { i < entry } else { i < seam };
            if !skip {
                assert_eq!(v, ramp(take_start + i as u64), "frame {k} of the playback");
            }
        }
    }

    #[test]
    fn a_queued_slot_takes_over_on_the_next_bar_line() {
        let (mut l, mut c) = looper();
        record(&mut l, &mut c, 0, 4, |_| 0.5);
        record_while_stopped(&mut l, &mut c, 1, 8);
        l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
        run(&mut l, &mut c, BAR + 100, |_| 0.0);
        l.command(LoopCommand::Play { slot: 1, switch: Switch::NextBar }, &mut c);
        let queued_at = l.now;
        run(&mut l, &mut c, 2 * BAR, |_| 0.0);
        let switched =
            c.events.iter().find(|e| e.1 == LoopEvent::Playing { slot: 1 } && e.0 > queued_at).map(|e| e.0).unwrap();
        let origin = l.origin.unwrap();
        assert!(switched > queued_at && (switched - origin) % BAR as u64 == 0, "{switched} {origin}");
        assert_eq!(switched - origin, 2 * BAR as u64);
    }

    #[test]
    fn loop_end_waits_for_the_loop_and_slots_of_different_length_alternate() {
        let (mut l, mut c) = looper();
        record(&mut l, &mut c, 0, 4, |_| 0.5);
        record_while_stopped(&mut l, &mut c, 1, 8);
        l.command(LoopCommand::Play { slot: 1, switch: Switch::LoopEnd }, &mut c);
        let start = l.now;
        run(&mut l, &mut c, BAR, |_| 0.0);
        l.command(LoopCommand::Play { slot: 0, switch: Switch::LoopEnd }, &mut c);
        run(&mut l, &mut c, 9 * BAR, |_| 0.0);
        l.command(LoopCommand::Play { slot: 1, switch: Switch::LoopEnd }, &mut c);
        run(&mut l, &mut c, 5 * BAR, |_| 0.0);
        let at: Vec<u64> = c
            .events
            .iter()
            .filter(|e| matches!(e.1, LoopEvent::Playing { .. }) && e.0 >= start)
            .map(|e| e.0 - start)
            .collect();
        assert_eq!(at, [0, 8 * BAR as u64, 12 * BAR as u64]);
    }

    #[test]
    fn stop_waits_for_the_bar_line_and_count_in_stop_is_at_once() {
        let (mut l, mut c) = looper();
        record(&mut l, &mut c, 2, 2, |_| 0.5);
        run(&mut l, &mut c, BAR / 2, |_| 0.0);
        l.command(LoopCommand::Stop, &mut c);
        run(&mut l, &mut c, BAR, |_| 0.0);
        let stopped = c.events.iter().find(|e| e.1 == LoopEvent::Stopped).unwrap().0;
        assert_eq!(stopped % BAR as u64, 0);
        assert!(!l.state().snapshot().running);

        let mut c = Collect::default();
        l.command(LoopCommand::Record { slot: 3, buffer: buffer() }, &mut c);
        run(&mut l, &mut c, 100, |_| 0.0);
        l.command(LoopCommand::Stop, &mut c);
        assert_eq!(events(&c), [LoopEvent::CountIn { slot: 3 }, LoopEvent::Stopped]);
        assert_eq!(c.freed, 1);
    }

    #[test]
    fn over_the_loudspeaker_nothing_records_while_a_loop_plays() {
        let (mut l, mut c) = looper();
        record(&mut l, &mut c, 0, 2, |_| 0.5);
        l.set_speaker(true);
        l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
        assert_eq!(c.events.last().unwrap().1, LoopEvent::Refused { slot: Some(1), why: Refusal::Busy });
        l.set_speaker(false);
        l.command(LoopCommand::Record { slot: 1, buffer: buffer() }, &mut c);
        run(&mut l, &mut c, 2 * BAR, |_| 0.0);
        assert_eq!(l.state().snapshot().recording, Some(1));
        assert_eq!(l.state().snapshot().playing, Some(0));
    }

    #[test]
    fn tempo_is_locked_while_loops_exist() {
        let (mut l, mut c) = looper();
        record(&mut l, &mut c, 0, 2, |_| 0.5);
        l.command(LoopCommand::Reset, &mut c);
        l.command(LoopCommand::Tempo { bpm: 90.0, beats_per_bar: 3 }, &mut c);
        assert_eq!(c.events.last().unwrap().1, LoopEvent::Tempo { bpm: 90.0, beats_per_bar: 3 });
        record(&mut l, &mut c, 0, 1, |_| 0.5);
        l.command(LoopCommand::Stop, &mut c);
        run(&mut l, &mut c, 2 * BAR, |_| 0.0);
        l.command(LoopCommand::Tempo { bpm: 100.0, beats_per_bar: 4 }, &mut c);
        assert_eq!(c.events.last().unwrap().1, LoopEvent::Refused { slot: None, why: Refusal::Tempo });
    }

    /// Records `bars` into `slot` from wherever the looper is, and lets it start playing.
    #[test]
    fn a_late_record_cuts_on_the_past_bar_line_and_plays_on_from_there() {
        let (mut l, mut c) = looper();
        let late = 2 * BAR as u64 / 5;
        l.command(LoopCommand::Record { slot: 0, buffer: buffer() }, &mut c);
        run_in(&mut l, &mut c, 3 * BAR + 3 * BAR / 10, 256, ramp);
        l.command_late(LoopCommand::Record { slot: 1, buffer: buffer() }, late, &mut c);
        let last = |c: &Collect| events(c)[c.events.len() - 2..].to_vec();
        assert_eq!(last(&c), [LoopEvent::Recorded { slot: 0, bars: 2 }, LoopEvent::Recording { slot: 1 }]);
        assert_eq!(l.take.unwrap().start, 3 * BAR as u64);

        run_in(&mut l, &mut c, 2 * BAR, 256, ramp);
        l.command_late(LoopCommand::Record { slot: 1, buffer: buffer() }, late, &mut c);
        assert_eq!(last(&c), [LoopEvent::Recorded { slot: 1, bars: 2 }, LoopEvent::Playing { slot: 1 }]);
        let since = l.now - 5 * BAR as u64;
        let out = run_in(&mut l, &mut c, 1000, 256, |_| 0.0);
        for (k, &v) in out.iter().enumerate().skip((ENTRY_S * RATE) as usize) {
            assert_eq!(v, ramp(3 * BAR as u64 + since + k as u64), "frame {k}");
        }

        l.command_late(LoopCommand::Stop, late, &mut c);
        run(&mut l, &mut c, 1, |_| 0.0);
        assert_eq!(events(&c).last(), Some(&LoopEvent::Stopped));
    }

    #[test]
    fn a_late_play_enters_the_loop_mid_way() {
        let (mut l, mut c) = looper();
        record(&mut l, &mut c, 0, 4, ramp);
        record_while_stopped(&mut l, &mut c, 1, 2);
        l.command(LoopCommand::Play { slot: 0, switch: Switch::NextBar }, &mut c);
        let start = l.now;
        run(&mut l, &mut c, BAR + BAR / 5, |_| 0.0);
        l.command_late(LoopCommand::Play { slot: 1, switch: Switch::NextBar }, BAR as u64 / 4, &mut c);
        assert_eq!(events(&c).last(), Some(&LoopEvent::Playing { slot: 1 }));
        assert_eq!(l.voice.unwrap().start, start + BAR as u64);

        let out = run(&mut l, &mut c, 100, |_| 0.0);
        assert!(out[60..].iter().all(|&v| v == 0.25), "{:?}", &out[60..]);
        let st = l.state().snapshot();
        assert_eq!((st.playing, st.bar), (Some(1), 0));
    }

    #[test]
    fn an_exported_loop_loads_back_and_plays_the_same() {
        let (mut l, mut c) = looper();
        record(&mut l, &mut c, 0, 2, ramp);
        run(&mut l, &mut c, 100, |_| 0.0);
        l.command(LoopCommand::Export { slot: 0, into: buffer() }, &mut c);
        l.command(LoopCommand::Export { slot: 0, into: buffer() }, &mut c);
        assert_eq!(events(&c).last(), Some(&LoopEvent::Refused { slot: Some(0), why: Refusal::Busy }), "{:?}", events(&c));
        run_in(&mut l, &mut c, 4 * BAR, 256, |_| 0.0);
        let (slot, audio, frames) = c.exported.take().unwrap_or_else(|| panic!("{:?}", events(&c)));
        let seam = (SEAM_S * RATE) as u64;
        assert_eq!((slot, frames), (0, 2 * BAR as u64 + seam));
        let original = l.slots[0].buffer.as_ref().unwrap()[..2 * frames as usize].to_vec();
        assert_eq!(&audio[..2 * frames as usize], &original[..]);

        l.command(LoopCommand::Reset, &mut c);
        let audio: Box<[f32]> = audio[..2 * frames as usize].into();
        l.command(LoopCommand::Load { slot: 3, audio, bars: 2 }, &mut c);
        assert_eq!(events(&c).last(), Some(&LoopEvent::Loaded { slot: 3, bars: 2 }));
        l.command(LoopCommand::Play { slot: 3, switch: Switch::NextBar }, &mut c);
        let out = run(&mut l, &mut c, 2 * BAR, |_| 0.0);
        let entry = (ENTRY_S * RATE) as usize;
        for (k, &v) in out.iter().enumerate().skip(entry) {
            assert_eq!(v, original[2 * k], "frame {k}");
        }
    }

    fn record(l: &mut Looper, c: &mut Collect, slot: usize, bars: usize, input: fn(u64) -> f32) {
        let bar = l.clock.samples_per_bar() as usize;
        l.command(LoopCommand::Record { slot, buffer: slot_buffer(RATE, l.clock.bpm, l.clock.beats_per_bar) }, c);
        let until_start = l.take.unwrap().start - l.now;
        run(l, c, until_start as usize + (bars - 1) * bar + 1, input);
        l.command(LoopCommand::Record { slot, buffer: buffer() }, c);
        run(l, c, bar, input);
    }

    fn record_while_stopped(l: &mut Looper, c: &mut Collect, slot: usize, bars: usize) {
        l.command(LoopCommand::Stop, c);
        run(l, c, BAR, |_| 0.0);
        record(l, c, slot, bars, |_| 0.25);
        l.command(LoopCommand::Stop, c);
        run(l, c, BAR, |_| 0.0);
    }
}
