//! The looper's control side. `fx::looper::Looper` runs in the output callback and knows slots only by index;
//! here they have names ("Verse", "Chorus", ...), the buffers for new takes are allocated, and what the looper
//! reports goes out on `[loop.status]`.
//!
//! ```text
//!   Command::Loop ──► Desk: name → slot, buffer ──► ring ──► Looper (audio thread)
//!   [loop.status] ◄── Reporter thread ◄── ring ◄── LoopEvent         buffers it lets go ──► dropped here
//! ```

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use fx::looper::{LoopCommand, LoopEvent, LoopState, Refusal, SLOTS, SONG_PARTS, Sink, Switch, slot_buffer};
use mq_bridge::{CanonicalMessage, Publisher};
use serde::{Deserialize, Serialize};

use crate::take::Job;

/// Commands waiting for the audio thread; a few at a time are plenty.
const COMMANDS: usize = 32;
/// Events and returned buffers: room for more than the commands can cause between two looks.
const EVENTS: usize = 256;
const IDLE: Duration = Duration::from_millis(5);
/// The most a command may reach back: speech takes 1-2 s, far less than the ring's 30 s.
const MAX_LATE_MS: u32 = 4000;

pub const DEFAULT_NAMES: [&str; SLOTS] = ["Intro", "Verse", "Chorus", "Bridge", "Solo", "Outro", "Loop 7", "Loop 8"];
/// Other words for a default name, lower case: German ones, and how Parakeet writes English ones said in German.
/// The names offered for a part; new parts get them in this order, without the intro: Verse, Chorus, ...
pub const PART_NAMES: [&str; 5] = ["Intro", "Verse", "Chorus", "Bridge", "Solo"];
pub(crate) const SYNONYMS: [(&str, &str); 3] = [("strophe", "verse"), ("refrain", "chorus"), ("korus", "chorus")];

/// What to do with a slot, on `[fx.control]` as `Command::Loop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopAction {
    /// The one button per slot: record it when empty, end the take when it is recording, else play it.
    Select,
    /// Record it, also over what it holds.
    Record,
    /// Without a slot: the one that played last, else the first that holds a loop.
    Play,
    Clear,
    /// Stop on the next bar line; needs no slot.
    Stop,
    /// Stop at once and clear every slot; needs no slot.
    Reset,
}

/// What travels on `[loop.status]`: `fx::looper::LoopEvent`, slots by index (`Guitar::slot_names`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoopStatus {
    CountIn {
        slot: usize,
    },
    Recording {
        slot: usize,
    },
    Recorded {
        slot: usize,
        bars: u32,
    },
    Playing {
        slot: usize,
    },
    Queued {
        slot: usize,
    },
    Stopped,
    Cleared {
        slot: usize,
    },
    Deleted {
        slot: usize,
    },
    /// From a saved song.
    Loaded {
        slot: usize,
        bars: u32,
    },
    Tempo {
        bpm: f32,
        beats_per_bar: u32,
    },
    /// `why`: empty, busy, tempo or slot.
    Refused {
        slot: Option<usize>,
        why: String,
    },
    /// The record button: everything played from now on counts.
    Listening,
    /// While listening: what the take holds so far.
    Hearing {
        bars: u32,
        passes: u32,
        bpm: f32,
    },
    /// The second tap: the loop is being cut.
    Cutting,
    /// The take plays as `slot`; `choices` are the bar counts `Command::TakeLength` may still pick.
    Took {
        slot: usize,
        bars: u32,
        bpm: f32,
        passes: u32,
        choices: Vec<u32>,
        #[serde(default)]
        start: u32,
        #[serde(default)]
        available: u32,
    },
    /// No loop came of the take; `why`: silence, full (all slots hold one) or busy.
    Missed {
        why: String,
    },
}

impl LoopStatus {
    pub fn to_message(&self) -> CanonicalMessage {
        CanonicalMessage::from(serde_json::to_string(self).unwrap_or_default())
    }
}

impl From<LoopEvent> for LoopStatus {
    fn from(e: LoopEvent) -> Self {
        match e {
            LoopEvent::CountIn { slot } => Self::CountIn { slot },
            LoopEvent::Recording { slot } => Self::Recording { slot },
            LoopEvent::Recorded { slot, bars } => Self::Recorded { slot, bars },
            LoopEvent::GridTake { slot, bars, bpm, start, available, suggested } => {
                Self::Took { slot, bars, bpm, passes: 0, choices: vec![suggested], start, available }
            }
            LoopEvent::Playing { slot } => Self::Playing { slot },
            LoopEvent::Queued { slot } => Self::Queued { slot },
            LoopEvent::Stopped => Self::Stopped,
            LoopEvent::Cleared { slot } => Self::Cleared { slot },
            LoopEvent::Deleted { slot } => Self::Deleted { slot },
            LoopEvent::Loaded { slot, bars } => Self::Loaded { slot, bars },
            LoopEvent::Tempo { bpm, beats_per_bar } => Self::Tempo { bpm, beats_per_bar },
            LoopEvent::Refused { slot, why } => {
                let why = match why {
                    Refusal::Empty => "empty",
                    Refusal::Busy => "busy",
                    Refusal::Tempo => "tempo",
                    Refusal::Slot => "slot",
                };
                Self::Refused { slot, why: why.into() }
            }
        }
    }
}

/// The names of the slots: found regardless of case and spaces around, with the German words for the defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Slots {
    names: [String; SLOTS],
}

impl Default for Slots {
    fn default() -> Self {
        Self { names: DEFAULT_NAMES.map(String::from) }
    }
}

/// Names compare as `Slots::find` does: case-insensitive, beyond ASCII too.
fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Slots {
    pub fn names(&self) -> &[String; SLOTS] {
        &self.names
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        let name = name.trim().to_lowercase();
        let by = |n: &str| self.names.iter().position(|s| s.to_lowercase() == n);
        by(&name).or_else(|| SYNONYMS.iter().find(|s| s.0 == name).and_then(|s| by(s.1)))
    }

    /// `false` for a slot out of range, an empty name, or one another slot has.
    /// `base`, else "base 2", "base 3", ...: the first that no other slot holding a loop has.
    pub fn numbered(&self, slot: usize, base: &str, bars: &[u32; SLOTS]) -> String {
        let held = |n: &str| (0..SLOTS).any(|s| s != slot && bars[s] > 0 && same(&self.names[s], n));
        (1..)
            .map(|k| if k == 1 { base.to_string() } else { format!("{base} {k}") })
            .find(|n| !held(n))
            .unwrap_or_default()
    }

    /// Names `slot`; an empty slot of that name takes the old name of `slot` instead.
    pub fn give(&mut self, slot: usize, name: &str) {
        let name = name.trim();
        if slot >= SLOTS || name.is_empty() {
            return;
        }
        if let Some(other) = (0..SLOTS).find(|&s| s != slot && same(&self.names[s], name)) {
            self.names[other] = self.names[slot].clone();
        }
        self.names[slot] = name.to_string();
    }

    pub fn rename(&mut self, slot: usize, name: &str) -> bool {
        let name = name.trim();
        let taken = self.find(name).is_some_and(|s| s != slot);
        if slot >= SLOTS || name.is_empty() || taken {
            return false;
        }
        self.names[slot] = name.to_string();
        true
    }
}

/// The audio thread's ends of the rings, for `Audio::start_with_looper`.
pub struct LoopAudio {
    commands: rtrb::Consumer<(LoopCommand, u64)>,
    events: rtrb::Producer<LoopEvent>,
    freed: rtrb::Producer<Box<[f32]>>,
    exported: rtrb::Producer<Exported>,
    captured: rtrb::Producer<(u64, Box<[f32]>)>,
}

/// A loop copied out of the looper: its slot, the stereo audio and how many frames of it hold the loop.
pub type Exported = (usize, Box<[f32]>, u64, u64);

impl LoopAudio {
    /// The commands that came in since the last callback, each with how many frames ago it was meant.
    pub fn next_command(&mut self) -> Option<(LoopCommand, u64)> {
        self.commands.pop().ok()
    }
}

impl Sink for LoopAudio {
    fn event(&mut self, e: LoopEvent) {
        let _ = self.events.push(e);
    }

    fn free(&mut self, buffer: Box<[f32]>) {
        // Full only if the reporter stopped: then leak it rather than free on the audio thread.
        if let Err(rtrb::PushError::Full(b)) = self.freed.push(buffer) {
            std::mem::forget(b);
        }
    }

    fn exported(&mut self, slot: usize, audio: Box<[f32]>, frames: u64, revision: u64) {
        if let Err(rtrb::PushError::Full((_, b, _, _))) = self.exported.push((slot, audio, frames, revision)) {
            std::mem::forget(b);
        }
    }

    fn captured(&mut self, from: u64, audio: Box<[f32]>) {
        if let Err(rtrb::PushError::Full((_, b))) = self.captured.push((from, audio)) {
            std::mem::forget(b);
        }
    }
}

/// The reporter's ends: what the looper says, and the buffers it is done with.
pub struct LoopReports {
    events: rtrb::Consumer<LoopEvent>,
    freed: rtrb::Consumer<Box<[f32]>>,
}

/// Where `Command::Loop` goes: names to slots, allocation, the queue to the audio thread.
pub struct Desk {
    pub(crate) remote_output: bool,
    pub(crate) remote_grid: Option<(f32, u32, Option<u64>)>,
    slots: Slots,
    commands: rtrb::Producer<(LoopCommand, u64)>,
    /// Set once the audio runs: its rate and the looper's state.
    attached: Option<(f32, Arc<LoopState>)>,
    switch: Switch,
    /// The slot last asked to play.
    last: Option<usize>,
    exported: rtrb::Consumer<Exported>,
    captured: rtrb::Consumer<(u64, Box<[f32]>)>,
    /// The record button's thread (`crate::take`).
    jobs: Option<std::sync::mpsc::Sender<Job>>,
    /// Counts `LoopAction::Reset`s: a take begun before one belongs to parts that are gone.
    generation: u64,
    slot_edits: [u64; SLOTS],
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
            last: None,
            exported,
            captured,
            jobs: None,
            generation: 0,
            slot_edits: [0; SLOTS],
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
    pub fn song(&mut self, parts: &[(usize, u32)], endless: bool) -> Result<(), String> {
        let len = parts.len().min(SONG_PARTS);
        let mut song = [(0, 0); SONG_PARTS];
        song[..len].copy_from_slice(&parts[..len]);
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
        let record = |slot| LoopCommand::Record { slot, buffer: slot_buffer(rate, st.bpm, st.beats_per_bar) };
        let cmd = match action {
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

    /// Asks the looper for a copy of `slot`; it comes back through `take_export`.
    pub fn export(&mut self, slot: usize) -> Result<(), String> {
        let Some((rate, state)) = &self.attached else { return Err("the looper is not running".into()) };
        let st = state.snapshot();
        self.send(LoopCommand::Export { slot, into: slot_buffer(*rate, st.bpm, st.beats_per_bar) }, 0)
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

    fn send(&mut self, cmd: LoopCommand, late: u64) -> Result<(), String> {
        let reset = matches!(cmd, LoopCommand::Reset);
        let edit = match &cmd {
            LoopCommand::Record { slot, buffer } | LoopCommand::RecordAligned { slot, buffer, .. }
                if !buffer.is_empty() =>
            {
                Some(*slot)
            }
            LoopCommand::Clear { slot }
            | LoopCommand::Delete { slot }
            | LoopCommand::Load { slot, .. }
            | LoopCommand::Place { slot, .. }
            | LoopCommand::TrimRecorded { slot, .. } => Some(*slot),
            _ => None,
        };
        self.commands.push((cmd, late)).map_err(|_| "the looper's queue is full".to_string())?;
        if reset {
            self.generation += 1;
        }
        if let Some(edits) = edit.and_then(|slot| self.slot_edits.get_mut(slot)) {
            *edits += 1;
        }
        Ok(())
    }
}

/// Publishes what the looper reports on `[loop.status]` and drops the buffers it let go.
pub(crate) struct Reporter {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Reporter {
    pub fn start(mut reports: LoopReports, status: Publisher) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("guitar-loop".into())
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    while reports.freed.pop().is_ok() {}
                    let mut idle = true;
                    while let Ok(e) = reports.events.pop() {
                        idle = false;
                        if let Err(e) = status.blocking_send(LoopStatus::from(e).to_message()) {
                            eprintln!("guitar_pal: loop status: {e}");
                        }
                    }
                    if idle {
                        std::thread::sleep(IDLE);
                    }
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_by_case_synonym_and_new_name() {
        let mut s = Slots::default();
        assert_eq!(s.find(" chorus "), Some(2));
        assert_eq!(s.find("Strophe"), Some(1));
        assert_eq!(s.find("REFRAIN"), Some(2));
        assert_eq!(s.find("nope"), None);
        assert!(s.rename(1, "Verse 2"));
        assert_eq!(s.find("verse 2"), Some(1));
        assert_eq!(s.find("strophe"), None);
        assert!(!s.rename(0, "chorus"));
        assert!(!s.rename(0, "  "));
        assert!(!s.rename(SLOTS, "x"));
    }

    #[test]
    fn select_records_an_empty_slot_and_ends_its_take() {
        let (mut desk, mut audio, _) = Desk::new();
        assert!(desk.act(LoopAction::Select, Some("verse")).is_err());
        let state = Arc::new(LoopState::default());
        desk.attach(8_000.0, state.clone());
        assert!(desk.act(LoopAction::Play, None).is_err());
        desk.act(LoopAction::Select, Some("Strophe")).unwrap();
        assert!(
            matches!(audio.next_command(), Some((LoopCommand::Record { slot: 1, buffer }, 0)) if !buffer.is_empty())
        );
        state.recording.store(1, Ordering::Relaxed);
        desk.act(LoopAction::Select, Some("verse")).unwrap();
        assert!(
            matches!(audio.next_command(), Some((LoopCommand::Record { slot: 1, buffer }, 0)) if buffer.is_empty())
        );
        state.recording.store(-1, Ordering::Relaxed);
        state.slot_bars[1].store(4, Ordering::Relaxed);
        desk.set_switch_at_loop_end(true);
        desk.act(LoopAction::Select, Some("verse")).unwrap();
        assert!(matches!(audio.next_command(), Some((LoopCommand::Play { slot: 1, switch: Switch::LoopEnd }, 0))));
        state.slot_bars[3].store(2, Ordering::Relaxed);
        desk.act(LoopAction::Play, None).unwrap();
        assert!(matches!(audio.next_command(), Some((LoopCommand::Play { slot: 1, .. }, 0))));

        state.recording.store(2, Ordering::Relaxed);
        desk.act_late(LoopAction::Select, Some("verse"), 500).unwrap();
        assert!(
            matches!(audio.next_command(), Some((LoopCommand::Record { slot: 2, buffer }, 4000)) if buffer.is_empty())
        );
        assert!(matches!(audio.next_command(), Some((LoopCommand::Play { slot: 1, .. }, 4000))));
    }

    #[test]
    fn new_parts_are_named_in_turn_and_a_taken_name_gets_a_number() {
        let (mut desk, mut audio, _) = Desk::new();
        let mut bars = [0; SLOTS];
        for (slot, want) in [(0, "Verse"), (1, "Chorus"), (2, "Bridge"), (3, "Solo"), (4, "Verse 2")] {
            assert_eq!(desk.name_new_part(slot, &bars), want);
            bars[slot] = 4;
        }
        let names = desk.slots().names().clone();
        assert_eq!(names[..5], ["Verse", "Chorus", "Bridge", "Solo", "Verse 2"].map(String::from));
        assert!(names.iter().enumerate().all(|(i, n)| !names[..i].contains(n)), "{names:?}");
        assert_eq!(desk.name_part(3, "Intro", &bars).unwrap(), "Intro");
        assert_eq!(desk.name_part(4, "Chorus", &bars).unwrap(), "Chorus 2");
        assert_eq!(desk.name_part(1, "chorus", &bars).unwrap(), "chorus");
        assert_eq!(desk.name_part(2, "Ä", &bars).unwrap(), "Ä");
        assert_eq!(desk.name_part(0, "ä", &bars).unwrap(), "ä 2");
        assert_eq!(desk.slots().find("Ä"), Some(2));

        desk.song(&[(3, 1), (0, 2), (1, 1)], true).unwrap();
        assert!(matches!(audio.next_command(), Some((LoopCommand::Song { len: 3, again: 1, .. }, 0))));
        desk.song(&[(3, 1), (0, 2)], false).unwrap();
        assert!(matches!(audio.next_command(), Some((LoopCommand::Song { len: 2, again: 0, .. }, 0))));
    }

    #[test]
    fn a_loaded_loop_comes_back_as_an_export() {
        let (mut desk, mut audio, _reports) = Desk::new();
        let mut looper = fx::looper::Looper::new(8_000.0);
        desk.attach(8_000.0, looper.state());
        // 120 BPM in 4/4 at 8 kHz: 16 000 frames a bar, and 40 of seam.
        let frames = 2 * 16_000 + 40;
        desk.load(2, vec![0.25; 2 * frames].into(), 2).unwrap();
        desk.export(2).unwrap();
        let (mut left, mut right) = (vec![0.0; 256], vec![0.0; 256]);
        for _ in 0..10 {
            while let Some((cmd, late)) = audio.next_command() {
                looper.command_late(cmd, late, &mut audio);
            }
            looper.process(&mut left, &mut right, &mut audio);
        }
        let (slot, pcm, got, _) = desk.take_export().expect("the export");
        assert_eq!((slot, got), (2, frames as u64));
        assert!(pcm[..2 * frames].iter().all(|&v| v == 0.25));
    }
}
