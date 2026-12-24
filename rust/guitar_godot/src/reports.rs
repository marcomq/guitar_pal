//! Reports from the audio side, passed on as signals.

use godot::prelude::*;
use guitar_pal::{LoopStatus, Music};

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
    pub(super) fn emit_music(&mut self, music: Music) {
        let mut s = self.signals();
        match music {
            Music::Note { midi, name, cents, .. } => s.note().emit(&GString::from(&name), midi as i64, cents as f64),
            Music::NoteOff { midi, .. } => s.note_off().emit(midi as i64),
            Music::Chord { name, .. } => s.chord().emit(&GString::from(&name.unwrap_or_default())),
            Music::Beat { bpm, .. } => s.beat().emit(bpm as f64),
            Music::BeatOff { .. } => s.beat_off().emit(),
            Music::Frame { freq: Some(freq), clarity, .. } => s.pitch().emit(freq as f64, clarity as f64),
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
            LoopStatus::Loaded { slot, bars } => self.emit_loop("loaded", Some(slot), bars, ""),
            LoopStatus::Restored { slot, bars } => self.emit_loop("restored", Some(slot), bars, ""),
            LoopStatus::Layers { slot, layers } => self.emit_loop("layers", Some(slot), layers, ""),
            LoopStatus::Retiming => self.emit_loop("retiming", None, 0, ""),
            LoopStatus::Retimed { bpm } => self.emit_loop("retimed", None, bpm.round() as u32, ""),
            LoopStatus::Refused { slot, why } => self.emit_loop("refused", slot, 0, &why),
            LoopStatus::Tempo { .. } => {}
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
