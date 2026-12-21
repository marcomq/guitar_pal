//! Reports from the audio side, passed on as signals.

use godot::prelude::*;
use guitar_pal::{LoopStatus, Music, Status, VoiceStatus};

use super::GuitarNode;

/// What the signal `take_event` carries. A kind sets only the fields it needs; `slot` -1 is none.
struct TakeEvent<'a> {
    kind: &'a str,
    slot: i64,
    bars: u32,
    bpm: f32,
    passes: u32,
    choices: &'a [u32],
    why: &'a str,
    start: u32,
    available: u32,
}

impl Default for TakeEvent<'_> {
    fn default() -> Self {
        Self { kind: "", slot: -1, bars: 0, bpm: 0.0, passes: 0, choices: &[], why: "", start: 0, available: 0 }
    }
}

impl GuitarNode {
    pub(super) fn emit_voice(&mut self, status: VoiceStatus) {
        let (kind, text, understood) = match status {
            VoiceStatus::Downloading => ("downloading", String::new(), false),
            VoiceStatus::Ready => ("ready", String::new(), false),
            VoiceStatus::Heard { text, understood } => ("heard", text, understood),
            VoiceStatus::Failed { message } => ("failed", message, false),
        };
        self.signals().voice_event().emit(&GString::from(kind), &GString::from(&text), understood);
    }

    pub(super) fn emit_status(&mut self, status: Status) {
        let mut s = self.signals();
        match status {
            Status::Guard { on } => s.guard().emit(on),
            Status::Notch { freq, depth_db } => s.notch().emit(freq as f64, depth_db as f64),
            Status::Released { freq } => s.released().emit(freq as f64),
            Status::Duck { db } => s.duck().emit(db as f64),
        }
    }

    pub(super) fn emit_music(&mut self, music: Music) {
        let mut s = self.signals();
        match music {
            Music::Note { midi, name, cents, .. } => s.note().emit(&GString::from(&name), midi as i64, cents as f64),
            Music::NoteOff { midi, .. } => s.note_off().emit(midi as i64),
            Music::Chord { name, .. } => s.chord().emit(&GString::from(&name.unwrap_or_default())),
            Music::Beat { bpm, .. } => s.beat().emit(bpm as f64),
            Music::BeatOff { .. } => s.beat_off().emit(),
            Music::Onset { .. } | Music::Frame { .. } => {}
        }
    }

    pub(super) fn emit_loop_status(&mut self, status: LoopStatus) {
        match status {
            LoopStatus::CountIn { slot } => self.emit_loop("count_in", Some(slot), 0, ""),
            LoopStatus::Recording { slot } => self.emit_loop("recording", Some(slot), 0, ""),
            LoopStatus::Recorded { slot, bars } => self.emit_loop("recorded", Some(slot), bars, ""),
            LoopStatus::Playing { slot } => self.emit_loop("playing", Some(slot), 0, ""),
            LoopStatus::Queued { slot } => self.emit_loop("queued", Some(slot), 0, ""),
            LoopStatus::Stopped => self.emit_loop("stopped", None, 0, ""),
            LoopStatus::Cleared { slot } => self.emit_loop("cleared", Some(slot), 0, ""),
            // Only the remote needs it; `Cleared` follows.
            LoopStatus::Deleted { .. } => {}
            LoopStatus::Loaded { slot, bars } => self.emit_loop("loaded", Some(slot), bars, ""),
            LoopStatus::Restored { slot, bars } => self.emit_loop("restored", Some(slot), bars, ""),
            LoopStatus::Refused { slot, why } => self.emit_loop("refused", slot, 0, &why),
            LoopStatus::Tempo { bpm, beats_per_bar } => {
                self.signals().tempo_changed().emit(bpm as f64, beats_per_bar as i64)
            }
            LoopStatus::Listening => self.emit_take(TakeEvent { kind: "listening", ..Default::default() }),
            LoopStatus::Cutting => self.emit_take(TakeEvent { kind: "cutting", ..Default::default() }),
            LoopStatus::Hearing { bars, passes, bpm } => {
                self.emit_take(TakeEvent { kind: "hearing", bars, passes, bpm, ..Default::default() })
            }
            LoopStatus::Took { slot, bars, bpm, passes, choices, start, available } => self.emit_take(TakeEvent {
                kind: "took",
                slot: slot as i64,
                bars,
                bpm,
                passes,
                choices: &choices,
                start,
                available,
                ..Default::default()
            }),
            LoopStatus::Missed { why } => self.emit_take(TakeEvent { kind: "missed", why: &why, ..Default::default() }),
        }
    }

    fn emit_loop(&mut self, kind: &str, slot: Option<usize>, bars: u32, why: &str) {
        let slot = slot.map_or(-1, |s| s as i64);
        self.signals().loop_event().emit(&GString::from(kind), slot, bars as i64, &GString::from(why));
    }

    fn emit_take(&mut self, e: TakeEvent) {
        let choices: PackedInt32Array = e.choices.iter().map(|&c| c as i32).collect();
        self.signals().take_event().emit(
            &GString::from(e.kind),
            e.slot,
            e.bars as i64,
            e.bpm as f64,
            e.passes as i64,
            &choices,
            &GString::from(e.why),
            e.start as i64,
            e.available as i64,
        );
    }
}
