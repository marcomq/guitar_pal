//! A looper with named parts: up to `SLOTS` loops of whole bars (verse, chorus, ...), one playing at a time,
//! switched on bar lines. Names live on the control side; here a slot is an index.
//!
//! ```text
//!   input ──► ring (last 3 min, always) ──copy [start + offset, end + seam)──► slot buffer
//!   slot buffer ──► voice (one playing, one fading out) ──► + output     metronome clicks ──► + output
//! ```
//!
//! A take is a span of the ring between two bar lines, so it can start where it should have started. `offset`
//! moves the span later by the round trip of the audio, so what was played on the beat lands on the beat. The
//! slot keeps a `seam` of input past its end: the next pass crossfades out of it into its start, so the loop has
//! no click.
//!
//! `process` runs on the audio thread: it never allocates, locks or frees. Slot buffers come in with
//! `LoopCommand::Record` and `Load` and go back through `Sink::free`; `Export` copies a loop out, a little
//! each callback, into a buffer it then hands to `Sink::exported`.
//!
//! Recorded afterwards: `Capture` copies a span of the ring out (`Sink::captured`), the control side finds the
//! loop in it (`crate::repeat`) and `Place` puts it back, playing as if it had begun where it was played. `Song`
//! plays slots one after another, each a number of times.
//!
//! `Layer` adds what is played to the loop that plays: a buffer as long as the loop, summed up pass after pass
//! and heard with it. The recording below stays as it was, so `Undo` and `Redo` take layers off and put them back.
//!
//! What a slot held before it was deleted, recorded over or trimmed stays here, one step back, for `Undo`.
//!
//! ```text
//! api        what goes in and comes out: LoopCommand, LoopEvent, Sink
//! state      LoopState, what the UI reads while it runs
//! take       recording: count-in, start and end on a bar line, copy out of the ring, trim
//! layers     what is played over a loop, on top of it
//! playback   the voice that plays and the one that fades, songs, volume
//! slots      what the slots hold: clear, delete, undo
//! transfer   loops in and out: load, place, retime, export, capture
//! ```

mod api;
mod layers;
mod playback;
mod slots;
mod state;
mod take;
#[cfg(test)]
mod tests;
mod transfer;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use crate::clock::BarClock;
use crate::params::Smoothed;
use crate::strike::Strikes;

pub use api::{LoopCommand, LoopEvent, Refusal, Sink, Switch};
pub use state::{LoopSnapshot, LoopState};

pub const SLOTS: usize = 8;
/// Layers on top of one loop.
pub const LAYERS: usize = 8;
/// 30 minutes of 2/4 at 240 BPM.
pub const MAX_BARS: u64 = 3600;
/// The longest take until `LoopCommand::Ring` sets another: 10 minutes of stereo are 230 MB at 48 kHz.
pub const DEFAULT_TAKE_S: f32 = 600.0;
/// The longest take that can be set.
pub const MAX_TAKE_S: f32 = 1800.0;
/// A loop that comes in instead of being recorded: the longest take, filled up to whole bars.
pub const MAX_LOADED_S: f32 = MAX_TAKE_S + 60.0;
/// Room in the ring for what is played while a take is copied out.
const RING_MARGIN_S: f32 = 4.0;
const SEAM_S: f32 = 0.005;
/// The first pass of a voice fades in this fast, against a click when the take starts mid-wave.
const ENTRY_S: f32 = 0.001;
const CLICK_S: f32 = 0.03;
/// Rises softly: a hard start sounds at every pitch, and `Strikes` would hear it.
const CLICK_RISE_S: f32 = 0.004;
/// The first beat of a bar, and the others.
const CLICK_HZ: [f32; 2] = [1600.0, 1000.0];
/// A strike this far from a beat, in beats, is meant for it; others are between the beats and not judged.
const ON_BEAT: f32 = 0.2;
const CLICK_GAIN: f32 = 0.15;
/// Audio an export copies per callback, for every `EXPORT_BLOCK_S` of it: 0.8 MB at 48 kHz, 10 minutes in 300 of them.
const EXPORT_S: f32 = 2.0;
const EXPORT_BLOCK_S: f32 = 0.005;
/// Audio a capture copies per callback: 0.8 MB at 48 kHz, 10 minutes in 300 callbacks.
const CAPTURE_S: f32 = 2.0;
/// The loudest a part can be set to, relative to how it was recorded.
pub const MAX_GAIN: f32 = 2.0;
/// The longest `LoopCommand::FadeOut`.
pub const MAX_FADE_S: f32 = 30.0;
/// Time constant of a part's volume on its way to a new setting.
const GAIN_MS: f32 = 10.0;
/// Parts of a song.
pub const SONG_PARTS: usize = 64;

/// A buffer for one slot at this tempo: `MAX_BARS` bars or `take_s` seconds, whichever is shorter, plus the seam.
/// Allocate it off the audio thread. The system backs it with memory only as far as it is recorded into.
pub fn slot_buffer(rate: f32, bpm: f32, beats_per_bar: u32, take_s: f32) -> Box<[f32]> {
    vec![0.0; 2 * capacity_frames(&BarClock::new(rate, bpm, beats_per_bar), take_s) as usize].into_boxed_slice()
}

/// A ring for takes of up to `take_s` seconds, for `LoopCommand::Ring`. Allocate it off the audio thread.
pub fn ring_buffer(rate: f32, take_s: f32) -> Box<[f32]> {
    vec![0.0; 2 * ((take_s + RING_MARGIN_S) * rate) as usize].into_boxed_slice()
}

/// A buffer an export of `bars` bars fits in.
pub fn export_buffer(rate: f32, bpm: f32, beats_per_bar: u32, bars: u32) -> Box<[f32]> {
    let clock = BarClock::new(rate, bpm, beats_per_bar);
    let frames = capacity_frames(&clock, DEFAULT_TAKE_S).max(bars as u64 * clock.samples_per_bar() + seam_frames(rate));
    vec![0.0; 2 * frames as usize].into_boxed_slice()
}

/// A buffer for a layer over a loop of `bars` bars, for `LoopCommand::Layer`. Allocate it off the audio thread.
pub fn layer_buffer(rate: f32, bpm: f32, beats_per_bar: u32, bars: u32) -> Box<[f32]> {
    vec![0.0; 2 * bars as usize * BarClock::new(rate, bpm, beats_per_bar).samples_per_bar() as usize].into_boxed_slice()
}

fn capacity_frames(clock: &BarClock, take_s: f32) -> u64 {
    let bar = clock.samples_per_bar();
    let bars = MAX_BARS.min((take_s * clock.rate) as u64 / bar).max(1);
    bars * bar + seam_frames(clock.rate)
}

/// Input a slot keeps past its loop, for the crossfade into its start.
pub fn seam_frames(rate: f32) -> u64 {
    (SEAM_S * rate) as u64
}

struct Slot {
    buffer: Option<Box<[f32]>>,
    /// Loop length in frames; 0 while empty or recording.
    len: u64,
    /// Frames of the buffer already copied from the ring.
    copied: u64,
    /// Frame of the original recording at which the loop now starts.
    start: u64,
    recorded_bars: u32,
    suggested_bars: u32,
    bar_energy: [f32; MAX_BARS as usize],
    /// As long as the loop each, stereo. The first `heard` play; `Redo` can put back the ones after them.
    layers: [Option<Box<[f32]>>; LAYERS],
    heard: usize,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            buffer: None,
            len: 0,
            copied: 0,
            start: 0,
            recorded_bars: 0,
            suggested_bars: 0,
            bar_energy: [0.0; MAX_BARS as usize],
            layers: Default::default(),
            heard: 0,
        }
    }
}

/// What `LoopCommand::Undo` brings back into `slot`, at the tempo it was recorded in.
struct Undo {
    slot: usize,
    clock: BarClock,
    before: Before,
}

#[allow(clippy::large_enum_variant, reason = "a box would be allocated on the audio thread")]
enum Before {
    Loop {
        held: Slot,
        /// It was deleted, not recorded over: the next loop in this slot is a new part.
        deleted: bool,
    },
    /// Only another range of the same recording.
    Range { start: u64, len: u64 },
}

/// Why a slot is emptied, and so whether `Undo` can bring its loop back.
#[derive(Clone, Copy, PartialEq)]
enum Clearing {
    Deleted,
    ToRecord,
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
    trim_quiet: bool,
}

impl Take {
    fn end(&self) -> u64 {
        self.end.unwrap_or(self.limit)
    }
}

/// The newest layer of `slot` while it is recorded, over the voice that began at `start`.
#[derive(Clone, Copy)]
struct Layering {
    slot: usize,
    start: u64,
    /// The first and the last frame of input that belong to it.
    from: u64,
    end: Option<u64>,
    offset: u64,
}

/// A loop on its way out: `done` of its `frames` copied into `into`.
struct Export {
    slot: usize,
    into: Box<[f32]>,
    frames: u64,
    done: u64,
}

/// A span of the ring on its way out: `done` frames of it copied into `into`.
struct Capture {
    from: u64,
    into: Box<[f32]>,
    done: u64,
}

#[derive(Clone, Copy)]
struct SongPlay {
    parts: [(usize, u32); SONG_PARTS],
    len: usize,
    again: usize,
    /// The part that plays; none before the first.
    at: Option<usize>,
    /// When the next part takes over.
    next: u64,
}

#[derive(Clone, Copy)]
struct Voice {
    slot: usize,
    start: u64,
    /// When it is first heard: later than `start` when it took over mid-way.
    entered: u64,
}

/// A voice on its way out: its gain falls from 1 to 0 over `frames`, `left` of them to go.
#[derive(Clone, Copy)]
struct Fade {
    voice: Voice,
    left: u64,
    frames: u64,
}

impl Fade {
    fn gain(&self) -> f32 {
        self.left as f32 / self.frames as f32
    }
}

/// The volume of a slot: `set` by the player, `now` on its way there.
struct Gain {
    set: f32,
    now: Smoothed,
}

pub struct Looper {
    rate: f32,
    clock: BarClock,
    /// The metronome's own tempo, beside the parts' one, until something plays or is recorded.
    free: Option<BarClock>,
    /// Frames processed so far: the time line of everything here.
    now: u64,
    /// The frame of bar 0 while running.
    origin: Option<u64>,
    ring: Box<[f32]>,
    /// Takes the place of `ring` once nothing is being copied out of that one.
    next_ring: Option<Box<[f32]>>,
    slots: [Slot; SLOTS],
    /// An emptied slot keeps its volume, so `Undo` brings it back too; a new part starts at 1.
    gains: [Gain; SLOTS],
    take: Option<Take>,
    /// The take before, ended, while the rest of it is copied.
    finishing: Option<Take>,
    layering: Option<Layering>,
    voice: Option<Voice>,
    fading: Option<Fade>,
    queued: Option<(usize, u64)>,
    stop_at: Option<u64>,
    count_in_until: u64,
    metronome: bool,
    /// Beat 0 of the clicks: `origin`, or while the metronome runs alone, a grid of its own.
    grid: Option<u64>,
    /// The control side waits for a take: over a loudspeaker the metronome keeps quiet for it.
    listening: bool,
    next_click: u64,
    click_beat: u64,
    click: (u64, f32),
    offset: u64,
    struck: Strikes,
    /// Whether headphones are connected, if anybody can tell.
    headphones: Option<bool>,
    /// Off: the input is recorded, but only the loops and clicks come out.
    monitor: bool,
    export: Option<Export>,
    capture: Option<Capture>,
    song: Option<SongPlay>,
    /// Slots to clear once their fade-out is through.
    clearing: [Option<Clearing>; SLOTS],
    undo: Option<Undo>,
    state: Arc<LoopState>,
}

impl Looper {
    /// Allocates the ring, for takes of up to `DEFAULT_TAKE_S`.
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            clock: BarClock::new(rate, 120.0, 4),
            free: None,
            now: 0,
            origin: None,
            ring: ring_buffer(rate, DEFAULT_TAKE_S),
            next_ring: None,
            slots: Default::default(),
            gains: std::array::from_fn(|_| Gain { set: 1.0, now: Smoothed::new(rate, GAIN_MS, 1.0) }),
            take: None,
            finishing: None,
            layering: None,
            voice: None,
            fading: None,
            queued: None,
            stop_at: None,
            count_in_until: 0,
            metronome: false,
            grid: None,
            listening: false,
            next_click: 0,
            click_beat: 0,
            click: (0, 0.0),
            offset: 0,
            struck: Strikes::new(rate, CLICK_HZ),
            headphones: Some(true),
            monitor: true,
            export: None,
            capture: None,
            song: None,
            clearing: [None; SLOTS],
            undo: None,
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

    /// Without headphones the microphone hears the loop: then nothing is recorded while one plays.
    pub fn set_headphones(&mut self, connected: Option<bool>) {
        self.headphones = connected;
    }

    fn speaker(&self) -> bool {
        self.headphones != Some(true)
    }

    /// Whether the input comes out too, besides being recorded.
    pub fn set_monitor(&mut self, on: bool) {
        self.monitor = on;
    }

    fn ring_frames(&self) -> u64 {
        (self.ring.len() / 2) as u64
    }

    fn seam(&self) -> u64 {
        seam_frames(self.rate)
    }

    fn next_bar(&self) -> u64 {
        match self.origin {
            Some(o) => o + self.clock.next_bar_at(self.now.saturating_sub(o)),
            None => self.now,
        }
    }

    fn start_transport(&mut self) {
        self.hurry_fade();
        self.origin = Some(self.now);
        self.click_beat = 0;
        self.next_click = self.now;
    }

    pub fn command(&mut self, cmd: LoopCommand, sink: &mut impl Sink) {
        match cmd {
            LoopCommand::Tempo { bpm, beats_per_bar } => self.set_tempo(bpm, beats_per_bar, sink),
            LoopCommand::Record { slot, buffer } => self.record(slot, buffer, sink),
            LoopCommand::FinishTake { slot } => {
                if let Some(t) = self.take.as_mut().filter(|t| t.slot == slot) {
                    t.trim_quiet = true;
                    self.record(slot, Box::new([]), sink);
                }
            }
            LoopCommand::TrimRecorded { slot, start, end } => self.trim_recorded(slot, start, end, sink),
            LoopCommand::Play { slot, switch } => self.play(slot, switch, sink),
            LoopCommand::Stop => self.stop(None, sink),
            LoopCommand::FadeOut { seconds } => self.stop(Some(seconds), sink),
            LoopCommand::Volume { slot, gain } => self.set_volume(slot, gain, sink),
            LoopCommand::Clear { slot } => self.clear_when_silent(slot, Clearing::ToRecord, sink),
            LoopCommand::Delete { slot } => self.clear_when_silent(slot, Clearing::Deleted, sink),
            LoopCommand::Undo { slot } => self.undo(slot, sink),
            LoopCommand::Layer { slot, buffer } => self.layer(slot, buffer, sink),
            LoopCommand::Redo { slot } => self.redo_layer(slot, sink),
            LoopCommand::Export { slot, into } => self.export(slot, into, sink),
            LoopCommand::Load { slot, audio, bars } => self.load(slot, audio, bars, sink),
            LoopCommand::Metronome(on) => self.metronome = on,
            LoopCommand::Listening(on) => self.listening = on,
            LoopCommand::Capture { from, into } => {
                if self.capture.is_some() {
                    sink.event(LoopEvent::Refused { slot: None, why: Refusal::Busy });
                    return sink.free(into);
                }
                self.capture = Some(Capture { from, into, done: 0 });
            }
            LoopCommand::Place { slot, audio, bars, tempo, anchor, adjust } => {
                self.place(slot, audio, bars, tempo, anchor, adjust, sink)
            }
            LoopCommand::Retime { bpm, audio, revisions } => self.retime(bpm, audio, revisions, sink),
            LoopCommand::Song { parts, len, again } => self.song(parts, len, again, sink),
            LoopCommand::Ring { buffer } => {
                if let Some(unused) = self.next_ring.replace(buffer) {
                    sink.free(unused);
                }
            }
            LoopCommand::Reset => self.reset(sink),
        }
    }

    fn set_tempo(&mut self, bpm: f32, beats_per_bar: u32, sink: &mut impl Sink) {
        if self.origin.is_some() || self.listening {
            return sink.event(LoopEvent::Refused { slot: None, why: Refusal::Tempo });
        }
        let old = self.click_clock();
        if self.slots.iter().any(|s| s.buffer.is_some()) {
            self.free = Some(BarClock::new(self.rate, bpm, self.clock.beats_per_bar));
            return self.regrid(old);
        }
        self.free = None;
        self.clock = BarClock::new(self.rate, bpm, beats_per_bar);
        self.regrid(old);
        sink.event(LoopEvent::Tempo { bpm: self.clock.bpm, beats_per_bar: self.clock.beats_per_bar });
    }

    fn click_clock(&self) -> BarClock {
        self.free.unwrap_or(self.clock)
    }

    /// The metronome goes back to the parts' tempo as soon as something plays or is recorded.
    fn follow_parts(&mut self) {
        if (self.origin.is_some() || self.listening)
            && let Some(old) = self.free.take()
        {
            self.regrid(old);
        }
    }

    /// Puts the ring from `LoopCommand::Ring` in place, unless a take or a capture needs the old one.
    fn change_ring(&mut self, sink: &mut impl Sink) {
        if !self.listening
            && self.take.is_none()
            && self.finishing.is_none()
            && self.capture.is_none()
            && let Some(next) = self.next_ring.take()
        {
            sink.free(std::mem::replace(&mut self.ring, next));
        }
    }

    /// Records `left`/`right` and adds the loop to them, in place. The metronome goes to `clicks`, as long as they
    /// are, to stay out of the effects.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], clicks: &mut [f32], sink: &mut impl Sink) {
        self.change_ring(sink);
        self.follow_parts();
        let ring_frames = self.ring_frames();
        let entry = ((ENTRY_S * self.rate) as u64).max(1);
        let seam = self.seam();
        for ((l, r), click) in left.iter_mut().zip(right.iter_mut()).zip(clicks.iter_mut()) {
            let at = 2 * (self.now % ring_frames) as usize;
            self.ring[at] = *l;
            self.ring[at + 1] = *r;
            let input = (*l, *r);
            self.judge(0.5 * (*l + *r));
            if !self.monitor {
                (*l, *r) = (0.0, 0.0);
            }
            if self.origin.is_some() {
                self.on_bar_line(sink);
            }
            if self.song.as_ref().is_some_and(|s| s.next == self.now) {
                self.next_part(sink);
            }
            let (mut pl, mut pr) = (0.0, 0.0);
            if let Some(v) = self.voice {
                let (a, b) = self.voice_frame(v, entry, seam);
                pl += a;
                pr += b;
            }
            if let Some(f) = self.fading {
                let g = f.gain();
                let (a, b) = self.voice_frame(f.voice, entry, seam);
                pl += a * g;
                pr += b * g;
                self.fading = (f.left > 1).then_some(Fade { left: f.left - 1, ..f });
            }
            // After the voice: it plays what is there, not what comes in now.
            self.layer_frame(input.0, input.1, sink);
            *click = self.click_sample();
            *l += pl;
            *r += pr;
            self.now += 1;
        }
        for slot in 0..SLOTS {
            if let Some(why) = self.clearing[slot]
                && !self.fades(slot)
            {
                self.clearing[slot] = None;
                self.clear(slot, why, sink);
            }
        }
        if let Some(t) = self.finishing
            && self.copy(t, self.now)
        {
            self.finishing = None;
            self.drop_quiet_bars(t, sink);
        }
        if let Some(t) = self.take {
            self.copy(t, self.now);
        }
        self.export_step(left.len(), sink);
        self.capture_step(sink);
        self.publish();
    }

    /// What happens on this frame: takes begin and end, slots take over, the transport stops.
    fn on_bar_line(&mut self, sink: &mut impl Sink) {
        let now = self.now;
        let new_take = self.take.is_some_and(|t| t.start == now);
        if let Some(t) = self.take.filter(|t| t.end() == now) {
            self.take = None;
            self.finish(t, sink);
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
            if self.holds(slot) {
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

    /// After another tempo than `old`, the metronome that runs alone goes on from where it is in its beat.
    fn regrid(&mut self, old: BarClock) {
        let clock = self.click_clock();
        let Some(grid) = self.grid.filter(|_| self.origin.is_none() && old != clock) else { return };
        let p = old.position(self.now.saturating_sub(grid));
        let beat = p.beat.min(clock.beats_per_bar - 1) as u64;
        let into = clock.beat_at(beat) + (p.phase as f64 * clock.samples_per_beat()) as u64;
        let grid = self.now.saturating_sub(into);
        self.grid = Some(grid);
        // The click of a beat that begins on this very frame is still to come.
        let due = self.next_click == self.now && into == clock.beat_at(beat);
        self.click_beat = beat + u64::from(!due);
        self.next_click = (grid + clock.beat_at(self.click_beat)).max(self.now);
    }

    /// How far a strike is off its beat, for whoever plays to the metronome.
    fn judge(&mut self, input: f32) {
        let struck = self.struck.push(input);
        let loop_heard = self.headphones == Some(false) && (self.voice.is_some() || self.fading.is_some());
        if !struck || !self.metronome || loop_heard {
            return;
        }
        let Some(at) = self.grid.and_then(|grid| self.now.checked_sub(self.offset + grid)) else { return };
        let clock = self.click_clock();
        let p = clock.position(at);
        let (beat, off) = if p.phase < 0.5 { (p.beat, p.phase) } else { (p.beat + 1, p.phase - 1.0) };
        if off.abs() <= ON_BEAT {
            self.state.strike_beat.store(beat % clock.beats_per_bar, Relaxed);
            self.state.strike_ms.set(off * 60_000.0 / clock.bpm);
            self.state.strikes.fetch_add(1, Relaxed);
        }
    }

    /// The microphone would hear the metronome: it is only to be seen then. The count-in comes before the take.
    fn hushed(&self) -> bool {
        let recording = self.take.is_some_and(|t| t.start <= self.now) || self.finishing.is_some();
        self.speaker() && (self.listening || recording)
    }

    fn click_sample(&mut self) -> f32 {
        match (self.origin, self.grid) {
            (Some(origin), _) => self.grid = Some(origin),
            (None, _) if !self.metronome => self.grid = None,
            (None, Some(_)) => {}
            (None, None) => (self.grid, self.click_beat, self.next_click) = (Some(self.now), 0, self.now),
        }
        let Some(grid) = self.grid else { return 0.0 };
        if self.now == self.next_click {
            if (self.metronome && !self.hushed()) || self.now < self.count_in_until {
                let downbeat = self.click_beat.is_multiple_of(self.click_clock().beats_per_bar as u64);
                self.click = (self.now, CLICK_HZ[usize::from(!downbeat)]);
            }
            self.click_beat += 1;
            self.next_click = grid + self.click_clock().beat_at(self.click_beat);
        }
        let (since, freq) = self.click;
        let t = (self.now - since) as f32 / self.rate;
        if freq == 0.0 || t >= CLICK_S {
            return 0.0;
        }
        let rise = (std::f32::consts::FRAC_PI_2 * (t / CLICK_RISE_S).min(1.0)).sin().powi(2);
        CLICK_GAIN * rise * (1.0 - t / CLICK_S).powi(2) * (std::f32::consts::TAU * freq * t).sin()
    }
}
