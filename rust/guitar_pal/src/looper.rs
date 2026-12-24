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
use std::sync::atomic::Ordering;

use fx::looper::{
    DEFAULT_TAKE_S, LoopCommand, LoopState, MAX_FADE_S, SLOTS, SONG_PARTS, Switch, export_buffer, layer_buffer,
    ring_buffer, slot_buffer,
};

use crate::take::Job;

pub(crate) use ends::Reporter;
pub use ends::{Exported, LoopAudio, LoopReports};
use names::same;
pub use names::{DEFAULT_NAMES, PART_NAMES, Slots};
pub use status::{LoopAction, LoopStatus};

/// Commands waiting for the audio thread; a few at a time are plenty.
const COMMANDS: usize = 32;
/// Events and returned buffers: room for more than the commands can cause between two looks.
const EVENTS: usize = 256;

/// What `Command::TrimTake` can choose from in a slot: the loop starts at bar `start` of the `available` ones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrimRange {
    pub start: u32,
    pub available: u32,
    /// The bars `Command::TakeLength` takes for the cut the app suggested; none once the take itself is gone.
    pub suggested: Option<u32>,
}

/// Where `Command::Loop` goes: names to slots, allocation, the queue to the audio thread.
pub struct Desk {
    slots: Slots,
    commands: rtrb::Producer<LoopCommand>,
    /// Set once the audio runs: its rate and the looper's state.
    attached: Option<(f32, Arc<LoopState>)>,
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
    /// The slot the last take went to, as long as the whole take is kept, with its `slot_edits` then.
    kept_take: Option<(usize, u64, TrimRange)>,
    /// The name each slot's loop had before it was deleted or replaced, for `undo`: another part may take the
    /// name meanwhile.
    deleted: [Option<String>; SLOTS],
    /// The same for the last edit sent, and the slot's revision before it: it counts once the looper has done it.
    replacing: [Option<(Option<String>, u64)>; SLOTS],
}

impl Desk {
    pub fn new() -> (Self, LoopAudio, LoopReports) {
        let (commands, commands_rx) = rtrb::RingBuffer::new(COMMANDS);
        let (events_tx, events) = rtrb::RingBuffer::new(EVENTS);
        let (freed_tx, freed) = rtrb::RingBuffer::new(EVENTS);
        let (exported_tx, exported) = rtrb::RingBuffer::new(SLOTS);
        let (captured_tx, captured) = rtrb::RingBuffer::new(2);
        let desk = Self {
            slots: Slots::default(),
            commands,
            attached: None,
            stop_fade_s: 0.0,
            take_s: DEFAULT_TAKE_S,
            last: None,
            exported,
            captured,
            jobs: None,
            generation: 0,
            slot_edits: [0; SLOTS],
            kept_take: None,
            deleted: Default::default(),
            replacing: Default::default(),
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

    /// The whole last take can be trimmed as `range` until `slot` is edited; `None` once the take is gone.
    pub(crate) fn keep_take(&mut self, kept: Option<(usize, TrimRange)>) {
        self.kept_take = kept.map(|(slot, range)| (slot, self.slot_edits[slot], range));
    }

    /// The range of the last take, if `slot` still holds a cut of it.
    pub(crate) fn kept_range(&self, slot: usize) -> Option<TrimRange> {
        self.kept_take.filter(|&(s, edits, _)| s == slot && self.slot_edits[s] == edits).map(|k| k.2)
    }

    /// What the part in `slot` can be trimmed to: bars of the whole last take, or else of what the slot holds.
    pub fn trim_range(&self, slot: usize) -> TrimRange {
        self.kept_range(slot).unwrap_or_else(|| {
            let Some((_, state)) = self.attached.as_ref().filter(|_| slot < SLOTS) else { return TrimRange::default() };
            let st = state.snapshot();
            TrimRange { start: st.slot_start[slot], available: st.slot_available[slot], suggested: None }
        })
    }

    pub(crate) fn set_jobs(&mut self, jobs: std::sync::mpsc::Sender<Job>) {
        self.jobs = Some(jobs);
    }

    /// Hands `job` to the record button's thread.
    pub(crate) fn job(&self, job: Job) -> Result<(), String> {
        self.jobs.as_ref().ok_or("no record button")?.send(job).map_err(|_| "the record button stopped".to_string())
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
        self.send(LoopCommand::Song { parts: song, len, again })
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
        self.send(LoopCommand::Ring { buffer: ring_buffer(*rate, seconds) })?;
        self.take_s = seconds;
        Ok(())
    }

    /// The volume of the part in `slot`: 1 as recorded, up to `fx::looper::MAX_GAIN`.
    pub fn volume(&mut self, slot: usize, gain: f32) -> Result<(), String> {
        self.send(LoopCommand::Volume { slot, gain })
    }

    pub fn act(&mut self, action: LoopAction, slot: Option<&str>) -> Result<(), String> {
        let Some((rate, state)) = self.attached.clone() else { return Err("the looper is not running".into()) };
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
                LoopCommand::Play { slot: slot.ok_or("no loop recorded yet")?, switch: Switch::LoopEnd }
            }
            LoopAction::Play => LoopCommand::Play { slot: needs_slot()?, switch: Switch::LoopEnd },
        };
        if let LoopCommand::Play { slot, .. } = cmd {
            self.last = Some(slot);
        }
        self.send(cmd)
    }

    /// Takes back the last delete, retake or trim; again, and the newer loop returns. Else takes the newest layer
    /// off. A deleted part gets its name back, numbered if another part has it by now.
    pub fn undo(&mut self) -> Result<(), String> {
        let Some((_, state)) = &self.attached else { return Err("the looper is not running".into()) };
        let st = state.snapshot();
        let slot = st.undo.ok_or("nothing to undo")?;
        self.settle_name(slot);
        self.send(LoopCommand::Undo { slot })?;
        if st.slot_bars[slot] == 0
            && let Some(name) = self.deleted[slot].take()
        {
            self.name_part(slot, &name, &st.slot_bars)?;
        }
        Ok(())
    }

    /// Puts the layer back that `undo` took off.
    pub fn redo(&mut self) -> Result<(), String> {
        let Some((_, state)) = &self.attached else { return Err("the looper is not running".into()) };
        let slot = state.snapshot().redo.ok_or("nothing to redo")?;
        self.send(LoopCommand::Redo { slot })
    }

    /// Records a layer over the part that plays; again, and it is done.
    pub fn layer(&mut self) -> Result<(), String> {
        let Some((rate, state)) = &self.attached else { return Err("the looper is not running".into()) };
        let st = state.snapshot();
        let slot = st.playing.ok_or("no part plays")?;
        let bars = if st.layering { 0 } else { st.slot_bars[slot] };
        self.send(LoopCommand::Layer { slot, buffer: layer_buffer(*rate, st.bpm, st.beats_per_bar, bars) })
    }

    /// Asks the looper for a copy of `slot`; it comes back through `take_export`.
    pub fn export(&mut self, slot: usize) -> Result<(), String> {
        let Some((rate, state)) = &self.attached else { return Err("the looper is not running".into()) };
        let st = state.snapshot();
        let bars = st.slot_bars.get(slot).copied().unwrap_or(0);
        self.send(LoopCommand::Export { slot, into: export_buffer(*rate, st.bpm, st.beats_per_bar, bars) })
    }

    /// Whether the audio is gone, which would answer an export.
    pub fn is_silent(&self) -> bool {
        self.exported.is_abandoned()
    }

    pub fn take_export(&mut self) -> Option<Exported> {
        self.exported.pop().ok()
    }

    /// Puts `bars` bars of stereo audio at the looper's tempo into `slot`.
    pub fn load(&mut self, slot: usize, audio: Box<[f32]>, bars: u32) -> Result<(), String> {
        self.send(LoopCommand::Load { slot, audio, bars })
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
        self.send(LoopCommand::Tempo { bpm, beats_per_bar })
    }

    pub fn metronome(&mut self, on: bool) -> Result<(), String> {
        self.send(LoopCommand::Metronome(on))
    }

    /// Whether `slot` holds a loop, and its revision.
    fn slot_now(&self, slot: usize) -> (bool, u64) {
        let Some((_, state)) = self.attached.as_ref().filter(|_| slot < SLOTS) else { return (false, 0) };
        let revision = state.slot_revision[slot].load(Ordering::Relaxed);
        (state.snapshot().slot_bars[slot] > 0, revision)
    }

    /// The name from before the last edit of `slot` is the one `undo` brings back, if the looper did that edit.
    fn settle_name(&mut self, slot: usize) {
        let revision = self.slot_now(slot).1;
        if let Some((name, _)) = self.replacing[slot].take_if(|(_, before)| *before != revision) {
            self.deleted[slot] = name;
        }
    }

    pub(crate) fn send(&mut self, cmd: LoopCommand) -> Result<(), String> {
        let reset = matches!(cmd, LoopCommand::Reset);
        let retime = matches!(cmd, LoopCommand::Retime { .. });
        let undo = matches!(cmd, LoopCommand::Undo { .. });
        let loaded = matches!(cmd, LoopCommand::Load { .. } | LoopCommand::Place { .. });
        let edit = match &cmd {
            LoopCommand::Record { slot, buffer } if !buffer.is_empty() => Some(*slot),
            LoopCommand::Clear { slot }
            | LoopCommand::Delete { slot }
            | LoopCommand::Undo { slot }
            | LoopCommand::Redo { slot }
            | LoopCommand::Layer { slot, .. }
            | LoopCommand::Load { slot, .. }
            | LoopCommand::Place { slot, .. }
            | LoopCommand::TrimRecorded { slot, .. } => Some(*slot),
            _ => None,
        };
        // Read before the audio thread gets the command: a delete or a retake empties the slot.
        let edit = edit.filter(|&slot| slot < SLOTS);
        let (held, revision) = edit.map_or((false, 0), |slot| self.slot_now(slot));
        if let Some(slot) = edit {
            self.settle_name(slot);
        }
        self.commands.push(cmd).map_err(|_| "the looper's queue is full".to_string())?;
        if reset {
            self.generation += 1;
            self.kept_take = None;
        }
        if reset {
            (self.deleted, self.replacing) = Default::default();
        }
        if retime {
            self.slot_edits.iter_mut().for_each(|edits| *edits += 1);
        }
        if let Some(slot) = edit {
            if !undo && (held || loaded) {
                self.replacing[slot] = Some((held.then(|| self.slots.names[slot].clone()), revision));
            }
            self.slot_edits[slot] += 1;
        }
        Ok(())
    }
}
