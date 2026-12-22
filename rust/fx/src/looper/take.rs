//! Recording: a take begins and ends on bar lines and is copied out of the ring into its slot.

use super::*;

impl Looper {
    pub(super) fn record(
        &mut self,
        slot: usize,
        buffer: Box<[f32]>,
        late: u64,
        downbeat: Option<u64>,
        sink: &mut impl Sink,
    ) {
        fn refuse(sink: &mut impl Sink, slot: usize, why: Refusal, buffer: Box<[f32]>) {
            sink.event(LoopEvent::Refused { slot: Some(slot), why });
            sink.free(buffer);
        }
        if slot >= SLOTS {
            return refuse(sink, slot, Refusal::Slot, buffer);
        }
        self.song = None;
        if let Some(t) = self.take.filter(|t| t.slot == slot) {
            if t.end.is_none() {
                self.end_take(t, self.bar_line(late), true, sink);
            }
            return sink.free(buffer);
        }
        let bar = self.clock.samples_per_bar();
        let bars = (((buffer.len() / 2) as u64).saturating_sub(self.seam()) / bar).min(MAX_BARS);
        if bars == 0 {
            return refuse(sink, slot, Refusal::Slot, buffer);
        }
        if self.origin.is_none() && self.fades(slot) {
            self.fading = None;
        }
        let playing = self.voice.is_some_and(|v| v.slot == slot) || self.fades(slot);
        let exporting = self.export.as_ref().is_some_and(|e| e.slot == slot);
        if playing
            || exporting
            || self.finishing.is_some_and(|t| t.slot == slot)
            || (self.speaker && self.voice.is_some())
        {
            return refuse(sink, slot, Refusal::Busy, buffer);
        }
        let start = if self.origin.is_none() {
            self.count_in(downbeat);
            sink.event(LoopEvent::CountIn { slot });
            self.count_in_until
        } else {
            self.bar_line(late)
        };
        // Record over another take: that one ends where this one begins.
        if let Some(t) = self.take.take() {
            let t = Take { end: Some(self.end_of(&t, t.end().min(start))), ..t };
            if t.end() < self.now { self.end_past(t, false, sink) } else { self.finish(t, sink) }
        }
        if self.queued.is_some_and(|(s, _)| s == slot) {
            self.queued = None;
        }
        self.make_room(slot, sink);
        self.slots[slot] = Slot { buffer: Some(buffer), ..Slot::default() };
        self.invalidate_slot(slot);
        let keep_playing = self.voice.is_some();
        let take = Take {
            slot,
            start,
            end: None,
            limit: start + bars * bar,
            offset: self.offset,
            keep_playing,
            trim_quiet: false,
        };
        self.take = Some(take);
        if start < self.now {
            self.began(take, sink);
        }
    }

    /// Starts the transport with one bar of count-in; with a `downbeat`, on the next bar of that remote grid.
    fn count_in(&mut self, downbeat: Option<u64>) {
        let bar = self.clock.samples_per_bar();
        self.start_transport();
        self.count_in_until = self.now + bar;
        if let Some(downbeat) = downbeat {
            let origin = downbeat + self.now.saturating_sub(downbeat).div_ceil(bar) * bar;
            self.origin = Some(origin);
            self.next_click = origin;
            self.count_in_until = origin + bar;
        }
    }

    /// Where a take ends that should end at `at`: on a bar line, at least one bar long, within its buffer.
    fn end_of(&self, t: &Take, at: u64) -> u64 {
        at.max(t.start + self.clock.samples_per_bar()).min(t.limit)
    }

    /// Lets the running take `t` end at `at`, at once when that is past; returns where it ends.
    pub(super) fn end_take(&mut self, t: Take, at: u64, switch: bool, sink: &mut impl Sink) -> u64 {
        let end = self.end_of(&t, at);
        let t = Take { end: Some(end), ..t };
        if end < self.now {
            self.take = None;
            self.end_past(t, switch, sink);
        } else {
            self.take = Some(t);
        }
        end
    }

    /// A take ended on a bar line that is past: what `on_bar_line` would have done there, at once.
    fn end_past(&mut self, t: Take, switch: bool, sink: &mut impl Sink) {
        self.finish(t, sink);
        self.copy(t, self.now);
        self.recorded(t, switch, sink);
    }

    pub(super) fn recorded(&mut self, t: Take, switch: bool, sink: &mut impl Sink) {
        let len = t.end() - t.start;
        let bar = self.clock.samples_per_bar();
        let bars = (len / bar) as u32;
        if t.trim_quiet {
            // Its last bar is still on its way in: `drop_quiet_bars` looks at it once it is there.
            let s = &mut self.slots[t.slot];
            (s.len, s.recorded_bars) = (len, bars);
        } else {
            self.slots[t.slot].len = len;
            sink.event(LoopEvent::Recorded { slot: t.slot, bars });
        }
        if switch && !t.keep_playing {
            self.switch_to(t.slot, t.end(), sink);
        }
    }

    /// A take that `FinishTake` ended is in completely: the quiet bars at its end go.
    pub(super) fn drop_quiet_bars(&mut self, t: Take, sink: &mut impl Sink) {
        let bar = self.clock.samples_per_bar();
        let s = &mut self.slots[t.slot];
        if !t.trim_quiet || s.recorded_bars == 0 {
            return;
        }
        let energy = &s.bar_energy[..s.recorded_bars as usize];
        let peak = energy.iter().copied().fold(0.0, f32::max);
        s.suggested_bars = energy.iter().rposition(|&e| e > peak * 0.0004).map_or(s.recorded_bars, |i| i as u32 + 1);
        s.len = s.suggested_bars as u64 * bar;
        self.grid_take_event(t.slot, sink);
    }

    pub(super) fn began(&mut self, t: Take, sink: &mut impl Sink) {
        sink.event(LoopEvent::Recording { slot: t.slot });
        if !t.keep_playing {
            self.fade_out();
        }
    }

    /// Moves an ended take to `finishing`; one still finishing there gets what the ring holds by now.
    pub(super) fn finish(&mut self, t: Take, sink: &mut impl Sink) {
        if let Some(old) = self.finishing.take() {
            self.copy(old, u64::MAX);
            self.drop_quiet_bars(old, sink);
        }
        self.finishing = Some(t);
    }

    /// Copies what the ring holds of `t` up to frame `upto` into its slot; `true` once all of it is there.
    pub(super) fn copy(&mut self, t: Take, upto: u64) -> bool {
        let ring_frames = self.ring_frames();
        let bar = self.clock.samples_per_bar();
        let total = t.end.map_or(t.limit, |e| e + self.seam()) - t.start;
        let s = &mut self.slots[t.slot];
        let Some(buf) = &mut s.buffer else { return true };
        let total = total.min((buf.len() / 2) as u64);
        let available = upto.min(self.now).saturating_sub(t.start + t.offset).min(total);
        while s.copied < available {
            let src = t.start + t.offset + s.copied;
            if self.now - src <= ring_frames {
                let (k, r) = (2 * s.copied as usize, 2 * (src % ring_frames) as usize);
                buf[k] = self.ring[r];
                buf[k + 1] = self.ring[r + 1];
                if s.copied.is_multiple_of(32) && s.copied < total - total % bar {
                    s.bar_energy[(s.copied / bar) as usize] += buf[k] * buf[k] + buf[k + 1] * buf[k + 1];
                }
            }
            s.copied += 1;
        }
        t.end.is_some() && s.copied >= total
    }

    pub(super) fn trim_recorded(&mut self, slot: usize, start: u32, end: u32, sink: &mut impl Sink) {
        if slot >= SLOTS || start >= end || end > self.slots[slot].recorded_bars || !self.holds(slot) {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Slot });
        }
        if self.taking(slot) {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Busy });
        }
        if !self.keeps_loop(slot) {
            let before = Before::Range { start: self.slots[slot].start, len: self.slots[slot].len };
            self.set_undo(Some(Undo { slot, clock: self.clock, before }), sink);
        }
        let bar = self.clock.samples_per_bar();
        self.slots[slot].start = start as u64 * bar;
        self.slots[slot].len = (end - start) as u64 * bar;
        self.invalidate_slot(slot);
        self.grid_take_event(slot, sink);
        self.play(slot, Switch::NextBar, 0, sink);
    }

    fn grid_take_event(&self, slot: usize, sink: &mut impl Sink) {
        let s = &self.slots[slot];
        let bar = self.clock.samples_per_bar();
        sink.event(LoopEvent::GridTake {
            slot,
            bars: (s.len / bar) as u32,
            bpm: self.clock.bpm,
            start: (s.start / bar) as u32,
            available: s.recorded_bars,
            suggested: s.suggested_bars,
        });
    }
}
