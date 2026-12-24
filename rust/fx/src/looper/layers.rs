//! Layers: what is played over a loop while it plays, as long as the loop and heard with it from then on.

use super::*;

impl Looper {
    /// A new layer over the loop that plays in `slot`, from now on; while one is recorded, this ends it instead.
    pub(super) fn layer(&mut self, slot: usize, buffer: Box<[f32]>, sink: &mut impl Sink) {
        if self.layering.is_some() {
            self.end_layer();
            return sink.free(buffer);
        }
        let voice = self.voice.filter(|v| v.slot == slot && self.holds(slot));
        let why = match voice {
            None => Some(Refusal::Empty),
            Some(_) if buffer.len() as u64 != 2 * self.slots[slot].len => Some(Refusal::Slot),
            Some(_) if self.over_speaker() => Some(Refusal::Speaker),
            Some(_) if self.taking(slot) || self.slots[slot].heard == LAYERS => Some(Refusal::Busy),
            Some(_) => None,
        };
        let (Some(v), None) = (voice, why) else {
            sink.event(LoopEvent::Refused { slot: Some(slot), why: why.unwrap_or(Refusal::Empty) });
            return sink.free(buffer);
        };
        self.set_undo(None, sink);
        self.drop_undone(slot, sink);
        let s = &mut self.slots[slot];
        s.layers[s.heard] = Some(buffer);
        s.heard += 1;
        let from = self.now.max(v.start + self.offset);
        self.layering = Some(Layering { slot, start: v.start, from, end: None, offset: self.offset });
    }

    /// What was played up to now still arrives, `offset` late.
    fn end_layer(&mut self) {
        if let Some(l) = self.layering.as_mut().filter(|l| l.end.is_none()) {
            l.end = Some(l.from.max(self.now + l.offset));
        }
    }

    /// Adds the input to the layer; it ends with the loop it is played over, or when the headphones are gone.
    pub(super) fn layer_frame(&mut self, left: f32, right: f32, sink: &mut impl Sink) {
        let Some(l) = self.layering else { return };
        if self.over_speaker() || !self.voice.is_some_and(|v| v.slot == l.slot && v.start == l.start) {
            self.end_layer();
        }
        let Some(l) = self.layering.filter(|l| self.now >= l.from) else { return };
        let seam = self.seam().max(1);
        let left_over = l.end.map_or(seam, |end| (end + seam).saturating_sub(self.now));
        let s = &mut self.slots[l.slot];
        if left_over == 0 {
            self.layering = None;
            return self.layers_changed(l.slot, sink);
        }
        let g = (self.now - l.from).min(left_over).min(seam) as f32 / seam as f32;
        let k = 2 * ((self.now - l.offset - l.start) % s.len) as usize;
        if let Some(layer) = &mut s.layers[s.heard - 1] {
            layer[k] += left * g;
            layer[k + 1] += right * g;
        }
    }

    /// The slot whose newest layer `Undo` takes off now: the one that plays.
    pub(super) fn top_layer(&self) -> Option<usize> {
        self.voice.map(|v| v.slot).filter(|&s| self.slots[s].heard > 0 && !self.taking(s))
    }

    /// The slot whose last undone layer `Redo` puts back now.
    pub(super) fn undone_layer(&self) -> Option<usize> {
        let undone = |s: &Slot| s.layers.get(s.heard).is_some_and(Option::is_some);
        self.voice.map(|v| v.slot).filter(|&s| undone(&self.slots[s]) && !self.taking(s))
    }

    pub(super) fn undo_layer(&mut self, slot: usize, sink: &mut impl Sink) {
        self.slots[slot].heard -= 1;
        self.layers_changed(slot, sink);
    }

    pub(super) fn redo_layer(&mut self, slot: usize, sink: &mut impl Sink) {
        if self.undone_layer() != Some(slot) {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Empty });
        }
        self.slots[slot].heard += 1;
        self.layers_changed(slot, sink);
    }

    /// Lets go of the layers of `slot` that `Redo` could put back.
    pub(super) fn drop_undone(&mut self, slot: usize, sink: &mut impl Sink) {
        let s = &mut self.slots[slot];
        s.layers[s.heard..].iter_mut().filter_map(Option::take).for_each(|b| sink.free(b));
    }

    fn layers_changed(&mut self, slot: usize, sink: &mut impl Sink) {
        self.invalidate_slot(slot);
        sink.event(LoopEvent::Layers { slot, layers: self.slots[slot].heard as u32 });
    }

    /// Only known loudspeakers count: nobody can tell on a computer, and there it is up to the player.
    fn over_speaker(&self) -> bool {
        self.headphones == Some(false)
    }
}
