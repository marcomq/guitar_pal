//! The looper's control side. `fx::looper::Looper` runs in the output callback and knows slots only by index;
//! here they have names ("Verse", "Chorus", ...), the buffers for new takes are allocated, and what the looper
//! reports goes out on `[loop.status]`.
//!
//! ```text
//!   Command::Loop ──► Desk: name → slot, buffer ──► ring ──► Looper (audio thread)
//!   [loop.status] ◄── Reporter thread ◄── ring ◄── LoopEvent         buffers it lets go ──► dropped here
//! ```

mod ends;
mod names;
mod status;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use fx::looper::{
    DEFAULT_TAKE_S, LoopCommand, LoopState, MAX_FADE_S, SLOTS, SONG_PARTS, Switch, export_buffer, ring_buffer,
    slot_buffer,
};

use crate::take::Job;

pub(crate) use ends::Reporter;
pub use ends::{Exported, LoopAudio, LoopReports};
pub(crate) use names::SYNONYMS;
use names::same;
pub use names::{DEFAULT_NAMES, PART_NAMES, Slots};
pub use status::{LoopAction, LoopStatus};

/// Commands waiting for the audio thread; a few at a time are plenty.
const COMMANDS: usize = 32;
/// Events and returned buffers: room for more than the commands can cause between two looks.
const EVENTS: usize = 256;
/// The most a command may reach back: speech takes 1-2 s, far less than what the ring holds.
const MAX_LATE_MS: u32 = 4000;

/// Where `Command::Loop` goes: names to slots, allocation, the queue to the audio thread.
pub struct Desk {
    pub(crate) remote_output: bool,
    pub(crate) remote_grid: Option<(f32, u32, Option<u64>)>,
    slots: Slots,
    commands: rtrb::Producer<(LoopCommand, u64)>,
    /// Set once the audio runs: its rate and the looper's state.
    attached: Option<(f32, Arc<LoopState>)>,
    switch: Switch,
    /// Seconds a loop fades out over on `LoopAction::Stop`; 0 stops at once.
    stop_fade_s: f32,
    /// The longest take the looper's ring holds, in seconds.
    take_s: f32,
    /// The slot last asked to play.
    last: Option<usize>,
    exported: rtrb::Consumer<Exported>,
    captured: rtrb::Consumer<(u64, Box<[f32]>)>,
    /// The record button's thread (`crate::take`).
    jobs: Option<std::sync::mpsc::Sender<Job>>,
    /// Counts `LoopAction::Reset`s: a take begun before one belongs to parts that are gone.
    generation: u64,
    slot_edits: [u64; SLOTS],
    /// The name each slot's loop had before it was deleted or replaced, for `undo`: another part may take the
    /// name meanwhile.
    deleted: [Option<String>; SLOTS],
}

impl Desk {
    pub fn new() -> (Self, LoopAudio, LoopReports) {
        let (commands, commands_rx) = rtrb::RingBuffer::new(COMMANDS);
        let (events_tx, events) = rtrb::RingBuffer::new(EVENTS);
        let (freed_tx, freed) = rtrb::RingBuffer::new(EVENTS);
        let (exported_tx, exported) = rtrb::RingBuffer::new(SLOTS);
        let (captured_tx, captured) = rtrb::RingBuffer::new(2);
        let desk = Self {
            remote_output: false,
            remote_grid: None,
            slots: Slots::default(),
            commands,
            attached: None,
            switch: Switch::LoopEnd,
            stop_fade_s: 0.0,
            take_s: DEFAULT_TAKE_S,
            last: None,
            exported,
            captured,
            jobs: None,
            generation: 0,
            slot_edits: [0; SLOTS],
            deleted: Default::default(),
        };
        let audio = LoopAudio {
            commands: commands_rx,
            events: events_tx,
            freed: freed_tx,
            exported: exported_tx,
            captured: captured_tx,
        };
        (desk, audio, LoopReports { events, freed })
    }

    pub fn attach(&mut self, rate: f32, state: Arc<LoopState>) {
        self.attached = Some((rate, state));
    }

    pub fn slots(&self) -> &Slots {
        &self.slots
    }

    pub(crate) fn attached(&self) -> Option<(f32, Arc<LoopState>)> {
        self.attached.clone()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn slot_edits(&self, slot: usize) -> u64 {
        self.slot_edits[slot]
    }

    pub(crate) fn set_jobs(&mut self, jobs: std::sync::mpsc::Sender<Job>) {
        self.jobs = Some(jobs);
    }

    /// Hands `job` to the record button's thread.
    pub(crate) fn job(&self, job: Job) -> Result<(), String> {
        self.jobs.as_ref().ok_or("no record button")?.send(job).map_err(|_| "the record button stopped".to_string())
    }

    pub(crate) fn command(&mut self, cmd: LoopCommand) -> Result<(), String> {
        self.send(cmd, 0)
    }

    pub(crate) fn take_captured(&mut self) -> Option<(u64, Box<[f32]>)> {
        self.captured.pop().ok()
    }

    /// Names the new part in `slot`: Verse, Chorus, Bridge, Solo, then Verse 2, ...; `bars` as in `LoopSnapshot`.
    pub fn name_new_part(&mut self, slot: usize, bars: &[u32; SLOTS]) -> String {
        let held = |n: &str| (0..SLOTS).any(|s| s != slot && bars[s] > 0 && same(&self.slots.names[s], n));
        let name = (1..)
            .flat_map(|k| PART_NAMES[1..].iter().map(move |b| if k == 1 { b.to_string() } else { format!("{b} {k}") }))
            .find(|n| !held(n))
            .unwrap_or_default();
        self.slots.give(slot, &name);
        name
    }

    /// Names `slot` `base`, or "base 2", ... when another part has it; the name it got.
    pub fn name_part(&mut self, slot: usize, base: &str, bars: &[u32; SLOTS]) -> Result<String, String> {
        let base = base.trim();
        if slot >= SLOTS || base.is_empty() {
            return Err(format!("can't name slot {slot} {base:?}"));
        }
        let name = self.slots.numbered(slot, base, bars);
        self.slots.give(slot, &name);
        Ok(name)
    }

    /// Plays `parts` (slot, times) in turn, over and over: from the start, or `endless` without a leading intro.
    /// An error for more than `SONG_PARTS`.
    pub fn song(&mut self, parts: &[(usize, u32)], endless: bool) -> Result<(), String> {
        let len = parts.len();
        let mut song = [(0, 0); SONG_PARTS];
        song.get_mut(..len).ok_or(format!("a song holds {SONG_PARTS} parts, not {len}"))?.copy_from_slice(parts);
        let intro =
            |&(s, _): &(usize, u32)| self.slots.names.get(s).is_some_and(|n| n.to_lowercase().starts_with("intro"));
        let again = if endless { song[..len].iter().position(|p| !intro(p)).unwrap_or(0) } else { 0 };
        self.send(LoopCommand::Song { parts: song, len, again }, 0)
    }

    pub fn rename(&mut self, slot: &str, name: &str) -> Result<(), String> {
        let i = self.slots.find(slot).ok_or_else(|| format!("no slot named {slot}"))?;
        if self.slots.rename(i, name) { Ok(()) } else { Err(format!("can't rename {slot} to {name:?}")) }
    }

    /// Whether a queued slot takes over on the next bar line or once the playing loop is through.
    pub fn set_switch_at_loop_end(&mut self, at_loop_end: bool) {
        self.switch = if at_loop_end { Switch::LoopEnd } else { Switch::NextBar };
    }

    /// Whether `LoopAction::Stop` fades out, and over how many seconds; 0 stops at once.
    pub fn set_stop_fade(&mut self, seconds: f32) {
        self.stop_fade_s = if seconds.is_finite() { seconds.clamp(0.0, MAX_FADE_S) } else { 0.0 };
    }

    pub(crate) fn take_seconds(&self) -> f32 {
        self.take_s
    }

    /// Sets how long a take can be; what was played before is no longer there to cut from.
    pub(crate) fn set_take_seconds(&mut self, seconds: f32) -> Result<(), String> {
        if seconds == self.take_s {
            return Ok(());
        }
        let Some((rate, _)) = &self.attached else { return Err("the looper is not running".into()) };
        self.send(LoopCommand::Ring { buffer: ring_buffer(*rate, seconds) }, 0)?;
        self.take_s = seconds;
        Ok(())
    }

    /// The volume of the part in `slot`: 1 as recorded, up to `fx::looper::MAX_GAIN`.
    pub fn volume(&mut self, slot: usize, gain: f32) -> Result<(), String> {
        self.send(LoopCommand::Volume { slot, gain }, 0)
    }

    pub fn act(&mut self, action: LoopAction, slot: Option<&str>) -> Result<(), String> {
        self.act_late(action, slot, 0)
    }

    /// As `act`, for one said `late_ms` ago: the looper cuts on the bar line nearest to then.
    pub fn act_late(&mut self, action: LoopAction, slot: Option<&str>, late_ms: u32) -> Result<(), String> {
        let Some((rate, state)) = self.attached.clone() else { return Err("the looper is not running".into()) };
        let late = (late_ms.min(MAX_LATE_MS) as f32 * rate / 1000.0) as u64;
        let needs_slot = || {
            let name = slot.ok_or_else(|| format!("{action:?} needs a slot"))?;
            self.slots.find(name).ok_or_else(|| format!("no slot named {name}"))
        };
        let st = state.snapshot();
        let take_s = self.take_s;
        let record = |slot| LoopCommand::Record { slot, buffer: slot_buffer(rate, st.bpm, st.beats_per_bar, take_s) };
        let cmd = match action {
            LoopAction::Stop if self.stop_fade_s > 0.0 => LoopCommand::FadeOut { seconds: self.stop_fade_s },
            LoopAction::Stop => LoopCommand::Stop,
            LoopAction::Reset => LoopCommand::Reset,
            LoopAction::Clear => LoopCommand::Delete { slot: needs_slot()? },
            LoopAction::Record => record(needs_slot()?),
            LoopAction::Play if slot.is_none() => {
                let full = st.slot_bars.iter().position(|&b| b > 0);
                let slot = st.playing.or(self.last).filter(|&s| st.slot_bars[s] > 0).or(full);
                LoopCommand::Play { slot: slot.ok_or("no loop recorded yet")?, switch: self.switch }
            }
            LoopAction::Play => LoopCommand::Play { slot: needs_slot()?, switch: self.switch },
            LoopAction::Select => {
                let slot = needs_slot()?;
                if st.recording == Some(slot) {
                    // Ends the take; an empty buffer allocates nothing.
                    LoopCommand::Record { slot, buffer: Box::new([]) }
                } else if st.slot_bars[slot] > 0 {
                    // Hands-free, a full slot also ends the take of another one.
                    if let Some(other) = st.recording.filter(|&r| r != slot) {
                        self.send(LoopCommand::Record { slot: other, buffer: Box::new([]) }, late)?;
                    }
                    LoopCommand::Play { slot, switch: self.switch }
                } else {
                    record(slot)
                }
            }
        };
        if let LoopCommand::Play { slot, .. } = cmd {
            self.last = Some(slot);
        }
        self.send(cmd, late)
    }

    /// Takes back the last delete, retake or trim; again, and the newer loop returns. A deleted part gets its
    /// name back, numbered if another part has it by now.
    pub fn undo(&mut self) -> Result<(), String> {
        let Some((_, state)) = &self.attached else { return Err("the looper is not running".into()) };
        let st = state.snapshot();
        let slot = st.undo.ok_or("nothing to undo")?;
        self.send(LoopCommand::Undo { slot }, 0)?;
        if st.slot_bars[slot] == 0
            && let Some(name) = self.deleted[slot].take()
        {
            self.name_part(slot, &name, &st.slot_bars)?;
        }
        Ok(())
    }

    /// Asks the looper for a copy of `slot`; it comes back through `take_export`.
    pub fn export(&mut self, slot: usize) -> Result<(), String> {
        let Some((rate, state)) = &self.attached else { return Err("the looper is not running".into()) };
        let st = state.snapshot();
        let bars = st.slot_bars.get(slot).copied().unwrap_or(0);
        self.send(LoopCommand::Export { slot, into: export_buffer(*rate, st.bpm, st.beats_per_bar, bars) }, 0)
    }

    pub fn take_export(&mut self) -> Option<Exported> {
        self.exported.pop().ok()
    }

    /// Puts `bars` bars of stereo audio at the looper's tempo into `slot`.
    pub fn load(&mut self, slot: usize, audio: Box<[f32]>, bars: u32) -> Result<(), String> {
        self.send(LoopCommand::Load { slot, audio, bars }, 0)
    }

    /// Names every slot at once; `false`, and nothing changed, for an empty name or one used twice.
    pub fn set_names(&mut self, names: [String; SLOTS]) -> bool {
        let lower: Vec<String> = names.iter().map(|n| n.trim().to_lowercase()).collect();
        let unique = lower.iter().enumerate().all(|(i, n)| !n.is_empty() && !lower[..i].contains(n));
        if unique {
            self.slots.names = names.map(|n| n.trim().to_string());
        }
        unique
    }

    pub fn tempo(&mut self, bpm: f32, beats_per_bar: u32) -> Result<(), String> {
        self.send(LoopCommand::Tempo { bpm, beats_per_bar }, 0)
    }

    pub fn metronome(&mut self, on: bool) -> Result<(), String> {
        self.send(LoopCommand::Metronome(on), 0)
    }

    fn holds_loop(&self, slot: usize) -> bool {
        self.attached.as_ref().is_some_and(|(_, state)| state.snapshot().slot_bars.get(slot).is_some_and(|&b| b > 0))
    }

    fn send(&mut self, cmd: LoopCommand, late: u64) -> Result<(), String> {
        let reset = matches!(cmd, LoopCommand::Reset);
        let undo = matches!(cmd, LoopCommand::Undo { .. });
        let loaded = matches!(cmd, LoopCommand::Load { .. } | LoopCommand::Place { .. });
        let edit = match &cmd {
            LoopCommand::Record { slot, buffer } | LoopCommand::RecordAligned { slot, buffer, .. }
                if !buffer.is_empty() =>
            {
                Some(*slot)
            }
            LoopCommand::Clear { slot }
            | LoopCommand::Delete { slot }
            | LoopCommand::Undo { slot }
            | LoopCommand::Load { slot, .. }
            | LoopCommand::Place { slot, .. }
            | LoopCommand::TrimRecorded { slot, .. } => Some(*slot),
            _ => None,
        };
        // Read before the audio thread gets the command: a delete or a retake empties the slot.
        let held = edit.filter(|&slot| !undo && self.holds_loop(slot));
        self.commands.push((cmd, late)).map_err(|_| "the looper's queue is full".to_string())?;
        if reset {
            self.generation += 1;
        }
        if let Some(slot) = held {
            self.deleted[slot] = Some(self.slots.names[slot].clone());
        } else if reset {
            self.deleted = Default::default();
        } else if loaded && let Some(name) = edit.and_then(|slot| self.deleted.get_mut(slot)) {
            *name = None;
        }
        if let Some(edits) = edit.and_then(|slot| self.slot_edits.get_mut(slot)) {
            *edits += 1;
        }
        Ok(())
    }
}
