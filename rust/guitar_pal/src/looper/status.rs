//! What travels on `[fx.control]` and `[loop.status]`.

use fx::looper::{LoopEvent, Refusal};
use mq_bridge::CanonicalMessage;
use serde::{Deserialize, Serialize};

/// What to do with a slot, on `[fx.control]` as `Command::Loop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopAction {
    /// Record it, also over what it holds; again, and the take ends.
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
    /// From a saved song.
    Loaded {
        slot: usize,
        bars: u32,
    },
    /// Undone: this loop is back, `Guitar::loop_state` tells whether it plays.
    Restored {
        slot: usize,
        bars: u32,
    },
    /// So many layers play over the part now: one is recorded, undone or put back.
    Layers {
        slot: usize,
        layers: u32,
    },
    Tempo {
        bpm: f32,
        beats_per_bar: u32,
    },
    /// All parts are being brought to another tempo; `Retimed` or `Refused` follows.
    Retiming,
    Retimed {
        bpm: f32,
    },
    /// `why`: empty, busy, tempo, slot, speaker or range (of `Command::Retime`).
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
            LoopEvent::Loaded { slot, bars } => Self::Loaded { slot, bars },
            LoopEvent::Restored { slot, bars } => Self::Restored { slot, bars },
            LoopEvent::Layers { slot, layers } => Self::Layers { slot, layers },
            LoopEvent::Tempo { bpm, beats_per_bar } => Self::Tempo { bpm, beats_per_bar },
            LoopEvent::Retimed { bpm } => Self::Retimed { bpm },
            LoopEvent::Refused { slot, why } => {
                let why = match why {
                    Refusal::Empty => "empty",
                    Refusal::Busy => "busy",
                    Refusal::Tempo => "tempo",
                    Refusal::Slot => "slot",
                    Refusal::Speaker => "speaker",
                };
                Self::Refused { slot, why: why.into() }
            }
        }
    }
}
