//! What the looper is doing, for the threads that watch it.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64};

use super::{Looper, SLOTS};
use crate::params::Param;

/// What the UI shows, written by `Looper::process` once per callback. Slots are -1 for none.
pub struct LoopState {
    /// Changes whenever the audio in a slot is replaced or cleared.
    pub slot_revision: [AtomicU64; SLOTS],
    pub running: AtomicBool,
    pub counting_in: AtomicBool,
    pub recording: AtomicI32,
    pub playing: AtomicI32,
    /// A loop is still heard on its way out.
    pub fading: AtomicBool,
    pub queued: AtomicI32,
    /// Bar within the playing loop, or since the take began.
    pub bar: AtomicU32,
    /// Length of the playing loop; 0 while only recording.
    pub bars: AtomicU32,
    /// Also of the metronome while it runs without a loop.
    pub beat: AtomicU32,
    pub beat_phase: Param,
    pub bpm: Param,
    /// The metronome's tempo: `bpm`, unless it has one of its own beside the parts.
    pub click_bpm: Param,
    pub beats_per_bar: AtomicU32,
    pub metronome: AtomicBool,
    /// Bars recorded in each slot, 0 = empty.
    pub slot_bars: [AtomicU32; SLOTS],
    /// The bars `LoopCommand::TrimRecorded` can choose from, and the one of them the loop starts at.
    pub slot_available: [AtomicU32; SLOTS],
    pub slot_start: [AtomicU32; SLOTS],
    /// Volume of each part, from `LoopCommand::Volume`.
    pub slot_gain: [Param; SLOTS],
    /// Frames processed so far, for `LoopCommand::Capture` and `Place`.
    pub frame: AtomicU64,
    /// The part of the song that plays, -1 without a song.
    pub song_part: AtomicI32,
    /// The slot `LoopCommand::Undo` can change back now.
    pub undo: AtomicI32,
    /// The slot `LoopCommand::Redo` can put a layer back on now.
    pub redo: AtomicI32,
    /// A layer is being recorded over the loop that plays.
    pub layering: AtomicBool,
    /// Layers heard on each part.
    pub slot_layers: [AtomicU32; SLOTS],
    /// Strikes on a beat of the metronome so far; the beat of the last one, and how many ms after it (before: below 0).
    pub strikes: AtomicU32,
    pub strike_beat: AtomicU32,
    pub strike_ms: Param,
}

/// A plain copy of `LoopState`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LoopSnapshot {
    pub running: bool,
    pub counting_in: bool,
    pub recording: Option<usize>,
    pub playing: Option<usize>,
    pub fading: bool,
    pub queued: Option<usize>,
    pub bar: u32,
    pub bars: u32,
    pub beat: u32,
    pub beat_phase: f32,
    pub bpm: f32,
    pub click_bpm: f32,
    pub beats_per_bar: u32,
    pub metronome: bool,
    pub slot_bars: [u32; SLOTS],
    pub slot_available: [u32; SLOTS],
    pub slot_start: [u32; SLOTS],
    pub slot_gain: [f32; SLOTS],
    pub frame: u64,
    pub song_part: Option<usize>,
    pub undo: Option<usize>,
    pub redo: Option<usize>,
    pub layering: bool,
    pub slot_layers: [u32; SLOTS],
    pub strikes: u32,
    pub strike_beat: u32,
    pub strike_ms: f32,
}

impl Default for LoopState {
    fn default() -> Self {
        Self {
            running: AtomicBool::new(false),
            slot_revision: std::array::from_fn(|_| AtomicU64::new(0)),
            counting_in: AtomicBool::new(false),
            recording: AtomicI32::new(-1),
            playing: AtomicI32::new(-1),
            fading: AtomicBool::new(false),
            queued: AtomicI32::new(-1),
            bar: AtomicU32::new(0),
            bars: AtomicU32::new(0),
            beat: AtomicU32::new(0),
            beat_phase: Param::new(0.0),
            bpm: Param::new(120.0),
            click_bpm: Param::new(120.0),
            beats_per_bar: AtomicU32::new(4),
            metronome: AtomicBool::new(false),
            slot_bars: std::array::from_fn(|_| AtomicU32::new(0)),
            slot_available: std::array::from_fn(|_| AtomicU32::new(0)),
            slot_start: std::array::from_fn(|_| AtomicU32::new(0)),
            slot_gain: std::array::from_fn(|_| Param::new(1.0)),
            frame: AtomicU64::new(0),
            song_part: AtomicI32::new(-1),
            undo: AtomicI32::new(-1),
            redo: AtomicI32::new(-1),
            layering: AtomicBool::new(false),
            slot_layers: std::array::from_fn(|_| AtomicU32::new(0)),
            strikes: AtomicU32::new(0),
            strike_beat: AtomicU32::new(0),
            strike_ms: Param::new(0.0),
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
            fading: self.fading.load(Relaxed),
            queued: slot(&self.queued),
            bar: self.bar.load(Relaxed),
            bars: self.bars.load(Relaxed),
            beat: self.beat.load(Relaxed),
            beat_phase: self.beat_phase.get(),
            bpm: self.bpm.get(),
            click_bpm: self.click_bpm.get(),
            beats_per_bar: self.beats_per_bar.load(Relaxed),
            metronome: self.metronome.load(Relaxed),
            slot_bars: std::array::from_fn(|i| self.slot_bars[i].load(Relaxed)),
            slot_available: std::array::from_fn(|i| self.slot_available[i].load(Relaxed)),
            slot_start: std::array::from_fn(|i| self.slot_start[i].load(Relaxed)),
            slot_gain: std::array::from_fn(|i| self.slot_gain[i].get()),
            frame: self.frame.load(Relaxed),
            song_part: slot(&self.song_part),
            undo: slot(&self.undo),
            redo: slot(&self.redo),
            layering: self.layering.load(Relaxed),
            slot_layers: std::array::from_fn(|i| self.slot_layers[i].load(Relaxed)),
            strikes: self.strikes.load(Relaxed),
            strike_beat: self.strike_beat.load(Relaxed),
            strike_ms: self.strike_ms.get(),
        }
    }
}

impl Looper {
    pub(super) fn publish(&self) {
        let st = &self.state;
        let slot = |s: Option<usize>| s.map_or(-1, |s| s as i32);
        let bar = self.clock.samples_per_bar();
        st.running.store(self.origin.is_some(), Relaxed);
        st.counting_in.store(self.origin.is_some() && self.now < self.count_in_until, Relaxed);
        let recording = self.take.filter(|t| t.start <= self.now).or(self.finishing.filter(|t| t.end() > self.now));
        st.recording.store(slot(recording.map(|t| t.slot)), Relaxed);
        st.playing.store(slot(self.voice.map(|v| v.slot)), Relaxed);
        st.fading.store(self.fading.is_some(), Relaxed);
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
        let p = self.origin.or(self.grid).map(|o| self.click_clock().position(self.now.saturating_sub(o)));
        st.beat.store(p.map_or(0, |p| p.beat), Relaxed);
        st.beat_phase.set(p.map_or(0.0, |p| p.phase));
        st.bpm.set(self.clock.bpm);
        st.click_bpm.set(self.click_clock().bpm);
        st.beats_per_bar.store(self.clock.beats_per_bar, Relaxed);
        st.metronome.store(self.metronome, Relaxed);
        st.frame.store(self.now, Relaxed);
        st.song_part.store(slot(self.song.as_ref().and_then(|s| s.at)), Relaxed);
        st.undo.store(slot(self.undoable().or(self.top_layer())), Relaxed);
        st.redo.store(slot(self.undone_layer()), Relaxed);
        st.layering.store(self.layering.is_some(), Relaxed);
        for (i, s) in self.slots.iter().enumerate() {
            st.slot_bars[i].store((s.len / bar) as u32, Relaxed);
            st.slot_available[i].store(s.recorded_bars, Relaxed);
            st.slot_start[i].store((s.start / bar) as u32, Relaxed);
            st.slot_gain[i].set(self.gains[i].set);
            st.slot_layers[i].store(s.heard as u32, Relaxed);
        }
    }
}
