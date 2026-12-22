//! Loops on their way in and out: loaded, placed, received, exported, and spans of the ring captured.

use super::*;

impl Looper {
    /// Takes in a loop from another device and plays it; a loop it replaces while playing goes on in place.
    #[allow(clippy::too_many_arguments, reason = "the fields of `LoopCommand::Receive`")]
    pub(super) fn receive(
        &mut self,
        slot: usize,
        audio: Box<[f32]>,
        bars: u32,
        bpm: f32,
        meter: u32,
        gain: f32,
        revision: u64,
        replace: Option<u64>,
        sink: &mut impl Sink,
    ) {
        if !self.can_receive(slot, replace) {
            sink.free(audio);
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Busy });
        }
        if self.origin.is_none() && self.slots.iter().all(|s| s.buffer.is_none()) {
            self.clock = BarClock::new(self.rate, bpm, meter);
            sink.event(LoopEvent::Tempo { bpm, beats_per_bar: meter });
        }
        if self.clock.bpm != bpm || self.clock.beats_per_bar != meter {
            sink.free(audio);
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Tempo });
        }
        let fills_its_bars = bars > 0 && (audio.len() / 2) as u64 >= bars as u64 * self.clock.samples_per_bar();
        let resume = if replace.is_some() && fills_its_bars { self.silence(slot) } else { None };
        if !self.load(slot, audio, bars, sink) {
            return;
        }
        self.set_volume(slot, gain, sink);
        self.state.received[slot].store(revision, Relaxed);
        if let Some(start) = resume {
            (self.queued, self.stop_at) = (None, None);
            self.switch_to(slot, start, sink);
        } else {
            self.play(slot, Switch::NextBar, 0, sink);
        }
    }

    /// Whether `slot` is free for a received loop, or still holds the revision `replace` that one is to replace.
    fn can_receive(&self, slot: usize, replace: Option<u64>) -> bool {
        if slot >= SLOTS
            || self.take.is_some()
            || self.finishing.is_some()
            || self.taking(slot)
            || self.clearing[slot].is_some()
        {
            return false;
        }
        match replace {
            Some(expected) => self.holds(slot) && self.state.slot_revision[slot].load(Relaxed) == expected,
            None => self.slots[slot].buffer.is_none(),
        }
    }

    /// `true` once the loop is in.
    pub(super) fn load(&mut self, slot: usize, audio: Box<[f32]>, bars: u32, sink: &mut impl Sink) -> bool {
        let frames = bars as u64 * self.clock.samples_per_bar();
        let why = if slot >= SLOTS || bars == 0 || ((audio.len() / 2) as u64) < frames {
            Some(Refusal::Slot)
        } else if [self.voice, self.fading.map(|f| f.voice)].iter().flatten().any(|v| v.slot == slot)
            || self.taking(slot)
        {
            Some(Refusal::Busy)
        } else {
            None
        };
        if let Some(why) = why {
            sink.event(LoopEvent::Refused { slot: Some(slot), why });
            sink.free(audio);
            return false;
        }
        self.forget(slot, sink);
        self.reset_volume_of_new_part(slot);
        self.put(slot, audio, bars, sink);
        true
    }

    /// `slot` holds the `bars` bars in `audio` from now on, instead of what is still there.
    fn put(&mut self, slot: usize, audio: Box<[f32]>, bars: u32, sink: &mut impl Sink) {
        self.clearing[slot] = None;
        self.empty(slot, sink);
        let (len, copied) = (bars as u64 * self.clock.samples_per_bar(), (audio.len() / 2) as u64);
        self.slots[slot] = Slot { buffer: Some(audio), len, copied, ..Slot::default() };
        self.invalidate_slot(slot);
        sink.event(LoopEvent::Loaded { slot, bars });
    }

    #[allow(clippy::too_many_arguments, reason = "the fields of `LoopCommand::Place`")]
    pub(super) fn place(
        &mut self,
        slot: usize,
        audio: Box<[f32]>,
        bars: u32,
        tempo: Option<(f32, u32)>,
        anchor: u64,
        adjust: bool,
        sink: &mut impl Sink,
    ) {
        let clock = tempo.map_or(self.clock, |(bpm, beats)| BarClock::new(self.rate, bpm, beats));
        let short = ((audio.len() / 2) as u64) < bars as u64 * clock.samples_per_bar();
        let why = if slot >= SLOTS || bars == 0 || short {
            Some(Refusal::Slot)
        } else if self.taking(slot) || (self.speaker && self.take.is_some()) {
            Some(Refusal::Busy)
        } else if clock != self.clock && self.tempo_fixed(slot) {
            Some(Refusal::Tempo)
        } else {
            None
        };
        if let Some(why) = why {
            sink.event(LoopEvent::Refused { slot: Some(slot), why });
            return sink.free(audio);
        }
        if !(adjust && self.keeps_loop(slot)) {
            self.make_room(slot, sink);
        }
        if tempo.is_some() {
            self.clock = clock;
            sink.event(LoopEvent::Tempo { bpm: self.clock.bpm, beats_per_bar: self.clock.beats_per_bar });
        }
        if self.fades(slot) {
            self.fading = None;
        } else {
            self.hurry_fade();
        }
        if self.voice.is_some_and(|v| v.slot == slot) {
            self.voice = None;
        }
        (self.song, self.queued, self.stop_at) = (None, None, None);
        self.put(slot, audio, bars, sink);
        let anchor = anchor.min(self.now);
        self.origin = Some(anchor);
        self.count_in_until = 0;
        let beat = self.clock.samples_per_beat();
        self.click_beat = ((self.now - anchor) as f64 / beat).ceil() as u64;
        self.next_click = anchor + self.clock.beat_at(self.click_beat);
        self.switch_to(slot, anchor, sink);
    }

    pub(super) fn export(&mut self, slot: usize, into: Box<[f32]>, sink: &mut impl Sink) {
        let why = match self.slots.get(slot) {
            None => Some(Refusal::Slot),
            Some(s) if s.len == 0 || self.clearing[slot].is_some() => Some(Refusal::Empty),
            Some(_) if self.export.is_some() || self.taking(slot) => Some(Refusal::Busy),
            Some(s) if ((into.len() / 2) as u64) < s.len => Some(Refusal::Slot),
            Some(_) => None,
        };
        if let Some(why) = why {
            sink.event(LoopEvent::Refused { slot: Some(slot), why });
            return sink.free(into);
        }
        let s = &self.slots[slot];
        let frames = (s.len + self.seam()).min(s.copied.saturating_sub(s.start)).min((into.len() / 2) as u64);
        self.export = Some(Export { slot, into, frames, done: 0 });
    }

    /// Copies the next piece of the export; hands it over once complete.
    pub(super) fn export_step(&mut self, sink: &mut impl Sink) {
        let Some(e) = &mut self.export else { return };
        let Some(buf) = &self.slots[e.slot].buffer else { return };
        let n = ((EXPORT_S * self.rate) as u64).max(1).min(e.frames - e.done);
        let (a, b) = (2 * e.done as usize, 2 * (e.done + n) as usize);
        let start = 2 * self.slots[e.slot].start as usize;
        e.into[a..b].copy_from_slice(&buf[start + a..start + b]);
        e.done += n;
        if e.done == e.frames
            && let Some(e) = self.export.take()
        {
            sink.exported(e.slot, e.into, e.frames, self.state.slot_revision[e.slot].load(Relaxed));
        }
    }

    /// Copies the next piece of the capture, as far as it is played; hands it over once complete.
    pub(super) fn capture_step(&mut self, sink: &mut impl Sink) {
        let ring_frames = self.ring_frames();
        let Some(c) = &mut self.capture else { return };
        let frames = (c.into.len() / 2) as u64;
        let upto = frames.min(self.now.saturating_sub(c.from)).min(c.done + ((CAPTURE_S * self.rate) as u64).max(1));
        while c.done < upto {
            let src = c.from + c.done;
            let k = 2 * c.done as usize;
            if self.now - src <= ring_frames {
                let r = 2 * (src % ring_frames) as usize;
                c.into[k] = self.ring[r];
                c.into[k + 1] = self.ring[r + 1];
            } else {
                (c.into[k], c.into[k + 1]) = (0.0, 0.0);
            }
            c.done += 1;
        }
        if c.done == frames
            && let Some(c) = self.capture.take()
        {
            sink.captured(c.from, c.into);
        }
    }
}
