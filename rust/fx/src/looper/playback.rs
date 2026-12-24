//! What is heard: the voice that plays, the one that fades out, songs and the volume of the parts.

use super::*;

impl Looper {
    pub(super) fn play(&mut self, slot: usize, switch: Switch, sink: &mut impl Sink) {
        if slot >= SLOTS {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Slot });
        }
        if !self.holds(slot) {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Empty });
        }
        self.song = None;
        if self.speaker() && self.take.is_some() {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Busy });
        }
        if self.voice.is_some_and(|v| v.slot == slot) && self.stop_at.is_none() {
            self.queued = None;
            return;
        }
        let Some(_) = self.origin else {
            self.start_transport();
            self.voice = Some(Voice { slot, start: self.now, entered: self.now });
            return sink.event(LoopEvent::Playing { slot });
        };
        let at = match (switch, self.voice) {
            (Switch::LoopEnd, Some(v)) => self.loop_end(v),
            _ => self.next_bar(),
        };
        self.stop_at = None;
        self.queued = Some((slot, at));
        sink.event(LoopEvent::Queued { slot });
    }

    /// When `v` comes round to its start, now or next.
    fn loop_end(&self, v: Voice) -> u64 {
        let len = self.slots[v.slot].len.max(1);
        v.start + (self.now - v.start).div_ceil(len) * len
    }

    /// The loop in `slot` was `old` frames long until now: what waits for its end comes sooner.
    pub(super) fn loop_shortened(&mut self, slot: usize, old: u64) {
        let Some(v) = self.voice.filter(|v| v.slot == slot && v.start <= self.now) else { return };
        let end = self.loop_end(v);
        if let Some((_, at)) = &mut self.queued {
            // One that waits for the next bar line comes no later than that anyway.
            *at = end.min(*at);
        }
        let len = self.slots[slot].len;
        if let Some(s) = &mut self.song {
            s.next = match s.at {
                None => end.min(s.next),
                Some(i) => (s.next - (old - len) * s.parts[i].1.max(1) as u64).max(self.now),
            };
        }
    }

    pub(super) fn stop(&mut self, fade_s: Option<f32>, sink: &mut impl Sink) {
        self.song = None;
        if self.origin.is_none() {
            return self.hurry_fade();
        }
        if self.count_in_until > self.now
            && let Some(t) = self.take.take()
        {
            self.origin = None;
            self.count_in_until = 0;
            if let Some(b) = self.slots[t.slot].buffer.take() {
                sink.free(b);
            }
            self.slots[t.slot] = Slot::default();
            return sink.event(LoopEvent::Stopped);
        }
        let Some(t) = self.take else {
            (self.origin, self.stop_at, self.queued) = (None, None, None);
            self.fade_out_over(fade_s.map_or(0, |s| (s.clamp(0.0, MAX_FADE_S) * self.rate) as u64));
            return sink.event(LoopEvent::Stopped);
        };
        let end = self.end_take(t, t.end().min(self.next_bar()));
        self.stop_at = Some(end);
        self.queued = None;
    }

    pub(super) fn song(&mut self, parts: [(usize, u32); SONG_PARTS], len: usize, again: usize, sink: &mut impl Sink) {
        if self.speaker() && self.take.is_some() {
            return sink.event(LoopEvent::Refused { slot: None, why: Refusal::Busy });
        }
        let len = len.min(SONG_PARTS);
        if len == 0 {
            self.song = None;
            return;
        }
        let next = match self.voice {
            Some(v) if self.slots[v.slot].len > 0 => self.loop_end(v),
            _ => {
                if self.origin.is_none() {
                    self.start_transport();
                }
                self.now
            }
        };
        (self.queued, self.stop_at) = (None, None);
        self.song = Some(SongPlay { parts, len, again: again.min(len - 1), at: None, next });
    }

    /// The next part of the song that holds a loop takes over now; without one, the song ends.
    pub(super) fn next_part(&mut self, sink: &mut impl Sink) {
        let Some(mut s) = self.song else { return };
        for _ in 0..s.len {
            let i = match s.at {
                None => 0,
                Some(a) if a + 1 < s.len => a + 1,
                Some(_) => s.again,
            };
            s.at = Some(i);
            let (slot, times) = s.parts[i];
            if slot < SLOTS && self.holds(slot) {
                s.next = self.now + self.slots[slot].len * times.max(1) as u64;
                self.song = Some(s);
                // The same loop again plays on, without a fade.
                if self.voice.is_some_and(|v| v.slot == slot) {
                    return;
                }
                return self.switch_to(slot, self.now, sink);
            }
        }
        self.song = None;
    }

    /// `slot` plays as if it had begun at `start`: a past one enters it mid-way.
    pub(super) fn switch_to(&mut self, slot: usize, start: u64, sink: &mut impl Sink) {
        self.fade_out();
        self.voice = Some(Voice { slot, start, entered: self.now });
        sink.event(LoopEvent::Playing { slot });
    }

    pub(super) fn fade_out(&mut self) {
        self.fade_out_over(0);
    }

    /// Fades the voice out over `frames`, at least the seam: shorter ones click.
    fn fade_out_over(&mut self, frames: u64) {
        if let Some(voice) = self.voice.take() {
            let frames = frames.max(self.seam()).max(1);
            self.fading = Some(Fade { voice, left: frames, frames });
        }
    }

    /// Something else is about to sound: a long fade-out goes on from its level, but ends within the seam.
    pub(super) fn hurry_fade(&mut self) {
        let seam = self.seam().max(1);
        if let Some(f) = self.fading.as_mut().filter(|f| f.left > seam) {
            // `gain` stays continuous: the ratio of `left` to `frames` is the same before and after.
            f.frames = (seam as f32 / f.gain()) as u64;
            f.left = seam;
        }
    }

    /// Whether `slot` is still heard on its way out.
    pub(super) fn fades(&self, slot: usize) -> bool {
        self.fading.is_some_and(|f| f.voice.slot == slot)
    }

    pub(super) fn set_volume(&mut self, slot: usize, gain: f32, sink: &mut impl Sink) {
        if slot >= SLOTS || !gain.is_finite() {
            return sink.event(LoopEvent::Refused { slot: Some(slot), why: Refusal::Slot });
        }
        self.gains[slot].set = gain.clamp(0.0, MAX_GAIN);
        if !self.fades(slot) && !self.voice.is_some_and(|v| v.slot == slot) {
            self.gains[slot].now.reset(self.gains[slot].set);
        }
    }

    /// A new part in `slot` is as loud as it was played; one that replaces another there, even one cleared
    /// just to be recorded again, keeps the volume.
    pub(super) fn reset_volume_of_new_part(&mut self, slot: usize) {
        let retaken = |u: &Undo| u.slot == slot && matches!(u.before, Before::Loop { deleted: false, .. });
        if !self.holds(slot) && !self.undo.as_ref().is_some_and(retaken) {
            self.gains[slot].set = 1.0;
            self.gains[slot].now.reset(1.0);
        }
    }

    pub(super) fn voice_frame(&mut self, v: Voice, entry: u64, seam: u64) -> (f32, f32) {
        let (a, b) = Self::frame_of(&self.slots, v, self.now, entry, seam);
        let gain = &mut self.gains[v.slot];
        let g = gain.now.next(gain.set);
        (a * g, b * g)
    }

    fn frame_of(slots: &[Slot; SLOTS], v: Voice, now: u64, entry: u64, seam: u64) -> (f32, f32) {
        let s = &slots[v.slot];
        let Some(buf) = &s.buffer else { return (0.0, 0.0) };
        if s.len == 0 || now < v.start {
            return (0.0, 0.0);
        }
        let t = now - v.start;
        let (pass, i) = (t / s.len, t % s.len);
        let at = |f: u64| {
            let f = f + s.start;
            let k = 2 * f as usize;
            if f < s.copied && k + 1 < buf.len() { (buf[k], buf[k + 1]) } else { (0.0, 0.0) }
        };
        let k = 2 * i as usize;
        let layers = s.layers[..s.heard].iter().flatten();
        let (la, lb) = layers.fold((0.0, 0.0), |(a, b), l| (a + l[k], b + l[k + 1]));
        let (a, b) = at(i);
        let g = ((now - v.entered.min(now)) as f32 / entry as f32).min(1.0);
        if pass > 0 && i < seam && s.copied >= s.start + s.len + seam {
            let x = i as f32 / seam as f32;
            let (ta, tb) = at(s.len + i);
            return ((a * x + ta * (1.0 - x) + la) * g, (b * x + tb * (1.0 - x) + lb) * g);
        }
        ((a + la) * g, (b + lb) * g)
    }
}
