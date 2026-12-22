//! What goes into the looper and what comes out of it.

use super::SONG_PARTS;

/// When a queued slot takes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    NextBar,
    /// When the loop that plays now comes round to its start.
    LoopEnd,
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant, reason = "a boxed song would be freed on the audio thread")]
pub enum LoopCommand {
    /// Align the silent recorder with the playback device between takes.
    Align {
        downbeat: u64,
    },
    /// A remote transfer uses an empty slot or replaces the expected revision of its copy.
    Receive {
        slot: usize,
        audio: Box<[f32]>,
        bars: u32,
        bpm: f32,
        meter: u32,
        /// As for `Volume`.
        gain: f32,
        revision: u64,
        replace: Option<u64>,
    },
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
    /// Like Record, with a remote downbeat on the local frame clock for a stopped transport.
    RecordAligned {
        slot: usize,
        buffer: Box<[f32]>,
        downbeat: u64,
    },
    FinishTake {
        slot: usize,
    },
    TrimRecorded {
        slot: usize,
        start: u32,
        end: u32,
    },
    /// Plays `slot` endlessly: at once when stopped, else at the `switch`. Its own slot again cancels a queued switch.
    Play {
        slot: usize,
        switch: Switch,
    },
    /// At once; a take ends on its bar line first. A count-in is cancelled, and a `FadeOut` that still sounds cut short.
    Stop,
    /// As `Stop`, but the loop fades out over `seconds`; while a take runs, it is a plain `Stop`.
    FadeOut {
        seconds: f32,
    },
    /// Sets the volume of the part in `slot`: 1 as recorded, up to `MAX_GAIN`. A new part starts at 1.
    Volume {
        slot: usize,
        gain: f32,
    },
    Clear {
        slot: usize,
    },
    Delete {
        slot: usize,
    },
    /// Swaps what `slot` holds with what it held before the last `Delete`, `Clear`, `Record`, `Place` or
    /// `TrimRecorded`: a second `Undo` brings the newer loop back. Only for `LoopSnapshot::undo`.
    Undo {
        slot: usize,
    },
    ClearReceived {
        slot: usize,
        revision: u64,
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
    /// Another ring, from `ring_buffer`: it bounds the length of a take. What the old one holds is gone; it stays
    /// until a running take or capture is through.
    Ring {
        buffer: Box<[f32]>,
    },
    /// Stops at once and empties every slot.
    Reset,
    /// Copies the ring from frame `from` (`LoopSnapshot::frame`) into `into`, stereo, and hands it to
    /// `Sink::captured` once that much is played; what the ring no longer holds stays silent. One at a time.
    Capture {
        from: u64,
        into: Box<[f32]>,
    },
    /// Puts a loop of `bars` bars into `slot` and plays it as if it had begun at frame `anchor`, bar 0 there:
    /// the loop goes on where the player is. With `tempo` (bpm, beats per bar), that tempo first; another one than
    /// now is refused while another slot holds a loop or a take runs. `adjust`: another cut of the take placed there before, so
    /// `Undo` still goes back to the loop from before that take.
    Place {
        slot: usize,
        audio: Box<[f32]>,
        bars: u32,
        tempo: Option<(f32, u32)>,
        anchor: u64,
        adjust: bool,
    },
    /// Plays `parts[..len]`, (slot, times) each, from the end of the loop playing now; after the last, again
    /// from `parts[again]`. Any other `Play`, `Stop`, `Record` or `Place` ends it.
    Song {
        parts: [(usize, u32); SONG_PARTS],
        len: usize,
        again: usize,
    },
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
    GridTake {
        slot: usize,
        bars: u32,
        bpm: f32,
        start: u32,
        available: u32,
        suggested: u32,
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
    Loaded {
        slot: usize,
        bars: u32,
    },
    /// `Undo` brought this loop back.
    Restored {
        slot: usize,
        bars: u32,
    },
    Tempo {
        bpm: f32,
        beats_per_bar: u32,
    },
    Refused {
        slot: Option<usize>,
        why: Refusal,
    },
}

/// Where the looper's reports and spent buffers go: rings to other threads, in the app.
pub trait Sink {
    fn event(&mut self, e: LoopEvent);
    fn free(&mut self, buffer: Box<[f32]>);
    /// The first `frames` of `audio` hold the loop of `slot`, from `LoopCommand::Export`.
    fn exported(&mut self, slot: usize, audio: Box<[f32]>, frames: u64, revision: u64) {
        let _ = (slot, frames, revision);
        self.free(audio);
    }
    /// `audio` holds the ring from frame `from` on, from `LoopCommand::Capture`.
    fn captured(&mut self, from: u64, audio: Box<[f32]>) {
        let _ = from;
        self.free(audio);
    }
}
